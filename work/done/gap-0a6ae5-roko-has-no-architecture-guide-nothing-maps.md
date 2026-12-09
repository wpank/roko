+++
id = "gap-0a6ae5"
kind = "gap"
title = "roko has no architecture guide: nothing maps the loop from request to merged work onto its code or records why it is shaped this way"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["docs"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "be75da577"
source = "audit:tmp/refactor-2026-12-09/audit/repo.md#docs-plan-2"
discovered_from = "audit:refactor-2026-12-09 repo (Docs plan, item 2)"
anchors = ["docs/ARCHITECTURE.md"]
lane = "docs"
links = { depends_on = [], blocks = [], related = ["bug-fff436"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test -f docs/ARCHITECTURE.md && grep -q 'run_graph_plan' docs/ARCHITECTURE.md && grep -q 'Why it is like this' docs/ARCHITECTURE.md && python3 tools/docs_integrity/check_markdown_links.py docs/ARCHITECTURE.md"

[[verify]]
command = "python3 -c \"import re,os,sys; t=open('docs/ARCHITECTURE.md').read(); m=sorted(p for p in set(re.findall(r'\\x60((?:crates|apps|scripts|tools|work|docs)/[^\\x60\\s<*]+)\\x60', t)) if not os.path.exists(p.split('::')[0].rstrip('/'))); print('missing:', m); sys.exit(1 if m else 0)\""

[closed]
at = 2026-12-09
at_ts = "2026-12-09T18:24:25Z"
commit = "be75da577"
by = "commit trailer"
executor = "claude-agent"
via = "manual"
size = "M"
forced = false
evidence = "be75da577 on work/refactor-arch adds docs/ARCHITECTURE.md: a one-page overview with a diagram of the loop, one section per hop (run sizing and plan generation, the plan run and the Graph engine, one try of a task, agent dispatch and providers, verification, delivery, persistence under .roko/, feedback and learning), the cross-cutting concerns (fail-closed safety, supervision and control, configuration, surfaces and external contracts, crate layering, parked features), a 'Why it is like this' list with ids, and how to resolve the ids the code cites. Every claim names its file and was checked against local main; where an audit note disagreed with the code, the guide follows the code. Both verify commands pass under sh and bash and fail without the file: the repository's Markdown path and anchor checker passes, and all 97 repository paths the guide cites in backticks exist; all 201 cited symbol names occur in crates/."
+++

## Problem

roko has no guide that explains how a request becomes checked, merged work in terms of the code that does each
step, or why that code is shaped the way it is. CLAUDE.md lists the subsystems and the commands.
`docs/v3/35-ARCHITECTURE.md` and `docs/v2/ARCHITECTURE-GUIDE.md` describe the system at the level of concepts, and
both carried lines about code that no longer exists (bug-fff436). A new engineer has to rebuild the loop from module
docs, work items and `git log`. The reasons behind the odd designs are scattered across comments that cite work-item
ids and across commit messages, and nothing collects them.

## Why it matters

Will asked for documentation that explains how things work and why (refactor round 2026-12-09). Engineers and
agents who change the plan path need to know which file owns each hop, which invariants hold (the checkpoint commit
point, the attempt opened before its prompt, fail-closed safety), which external contracts must stay compatible, and
which parts are not wired.

## Where

- `docs/ARCHITECTURE.md` (new).
- Sources: the "How this area works, and why" sections of the audit files in `tmp/refactor-2026-12-09/audit/`, item 2
  of the "Docs plan" in `tmp/refactor-2026-12-09/audit/repo.md`, CLAUDE.md, the crates' module docs, `work/` items and
  `git log`.

## Current state

There is no `docs/ARCHITECTURE.md`. The audits of 2026-12-09 checked each area's architecture against the code and
wrote it down in local notes only.

## Plan

1. Write a one-page overview: what roko does, the loop from request to persisted result, a diagram, a glossary.
2. Write one section per hop: run sizing and plan generation, the plan run and the Graph engine, one try of a task,
   agent dispatch and providers, verification, delivery, persistence under `.roko/`, feedback and learning.
3. Write the cross-cutting sections: safety and why it fails closed, supervision and control, configuration, the
   surfaces and the external contracts, crate layering and how it is enforced, parked features.
4. Write "Why it is like this": the non-obvious decisions, each with its work item, decision or commit id.
5. Name the file (and function where useful) for every claim, check each one in the code, and describe only live
   paths, so the dead-code deletions in flight do not make the guide stale.

## Done when

- `docs/ARCHITECTURE.md` exists, covers the sections above, and passes the repository's Markdown path and anchor
  checker (`python3 tools/docs_integrity/check_markdown_links.py docs/ARCHITECTURE.md`).
- Every repository path it cites in backticks exists (the second `[[verify]]`), so a later change that moves or
  deletes cited code makes the verify fail and shows the guide needs updating.

## Notes

- Describe the code as it is on local `main`; no counts that rot (members, LOC, routes, tests).
- Out of scope: `CONTRIBUTING.md` and `docs/README.md` (worker NB3 of the same round), CLAUDE.md fixes (REPO-19),
  crate READMEs (REPO-18).

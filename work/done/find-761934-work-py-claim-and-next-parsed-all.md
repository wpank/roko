+++
id = "find-761934"
kind = "finding"
title = "work.py claim and next parsed all ~3,000 item files, though only the open ones can be claimed, picked or conflict"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["tools/work"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "0d219fdf5"
source = "audit performance PERF-03 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/performance.md#PERF-03"
anchors = ["tools/work.py::load", "tools/work.py::may_be_open", "tools/test_work.py::TestFolders"]
lane = "tracker"
parent = "spec-1e1b45"
links = { depends_on = [], blocks = [], related = ["find-6dd752"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "python3 -m unittest tools.test_work.TestFolders.test_claim_and_next_read_only_the_open_items_wherever_they_lie"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T18:07:31Z"
commit = "0d219fdf5"
forced = false
evidence = "0d219fdf5: load(root, open_only=True) (tools/work.py) returns only the open items, wherever they lie, and parses the TOML only of files whose front matter may name an open status (may_be_open trusts a lone status = \"closed-status\" line; any other front matter is parsed); cmd_next and cmd_claim (index(open_only=True)) use it, other commands still read every item. Real repo: 276 open items in 0.29-0.30 s against 3,013 items in 1.21-1.47 s, the same open set. test_claim_and_next_read_only_the_open_items_wherever_they_lie: an open item left in done/ is offered and claimable, a closed one in items/ is not, a closed file that does not parse is skipped unread, and one whose status line is written another way is parsed. python3 -m unittest discover -s tools: 160 OK."
+++

## Problem

`work.py claim` and `next` parsed the TOML front matter of every item file under work/ (`index()`, `load()`: 3,013
files, 0.5 to 1.2 s here), though only open items can be claimed, picked, hold a claim's files or be waited on: a
closed item reads the same as a missing one to `claim_conflicts` and `pick_next`.

## Why it matters

A fixed cost on every pick and claim that grows with history (done/ grows by about a hundred items a week in rounds).

## Where

`tools/work.py::load` (`open_only`), `tools/work.py::may_be_open`, `tools/work.py::index`; used by `cmd_next` and
`cmd_claim`.

## Current state

Fixed on branch work/r4-workpy-perf.

## Plan

Done: `load(root, open_only=True)` returns only the open items, wherever they lie (an open item left in done/ still
counts), and parses the TOML only of files whose front matter may name an open status: a file whose one `status` key
line is work.py's `status = "<closed status>"` is skipped; any other front matter is parsed and judged by its TOML.
`claim` and `next` use it; every other command still reads all items (render, close, sync and the views need history).

## Done when

The `[[verify]]` test passes: an open item in done/ is offered and claimable, a closed one in items/ is not, a closed
file that does not parse is skipped unread, and one whose status line is written another way is parsed.

## Notes

Discovered by the round 4 performance audit (PERF-03). The audit's second step, a parsed-front-matter cache for the
commands that read history, is not done: those commands are rarer, and a cache adds an on-disk index to keep valid.

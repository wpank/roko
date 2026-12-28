+++
id = "bug-16780d"
kind = "bug"
title = "tools/work.py edits and moves item files with no lock and writes them in place, so concurrent sessions lose changes and a kill leaves an item in two folders"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["tools/work"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "e842ee91a"
source = "audit durability DUR-08 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/durability.md#DUR-08"
anchors = ["tools/work.py::move", "tools/work.py::close_item", "tools/work.py::items_lock", "tools/work.py::atomic_write_text"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -n '\\.write_text(' tools/work.py && grep -q 'def items_lock' tools/work.py && python3 -m unittest tools.test_work.TestItemWrites"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T18:08:09Z"
commit = "68561afa8"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "68561afa8: every tools/work.py command that changes items or the views holds the checkout item lock .roko/work.lock (fcntl.flock, re-entrant, taken before the claims lock); atomic_write_text replaces every file whole (an O_EXCL staging file, F_FULLFSYNC or fsync, rename, directory sync, mode kept); move rewrites the item in place and then renames it, so it is never in two folders. Red first (TestItemWrites): a close did not wait for the held lock, a kill mid-move left the item in items/ and done/, work.py had eleven .write_text( calls; all pass now. Checks: python3 -m unittest discover -s tools -p test_*.py, 155 tests OK."
+++

## Problem

`tools/work.py` changed item files with no lock and wrote them in place. `close_item` read, rewrote and moved an item
without a lock (only the claim file's deletion took `claims_lock()`); `move()` did `dest.write_text(text)` and then
`unlink()`ed the old file; `retire-verify`, `new`, the generated views and claim files were written in place or with a
fixed staging name and no fsync.

So two sessions changing one item in one checkout (the post-commit hook's `sync` and a worker's `close`, a sweep's
`apply-verdicts` and a note) lost one change: the last `write_text` won. A reader in another session could read a
half-written item. A kill between the write and the unlink left the item in both `items/` and `done/`, and `duplicate
id` then failed every command until someone fixed it by hand.

## Why it matters

Goal tooling: parallel agents (work-batch) and the commit hook edit the same checkout's items; the work graph is how
roko tracks its own work. Found by the round-3 durability audit (DUR-08).

## Where

`tools/work.py`: `move`, `close_item`, `cmd_close`, `cmd_sync`, `cmd_retire_verify`, `cmd_apply_verdicts`,
`cmd_new`, `cmd_park`, `cmd_unpark`, `cmd_tidy`, `render_root` and `cmd_render` (the views), `write_claim`.

## Current state

At main 6cc95ee07 as described.

## Plan

1. One lock per checkout, `.roko/work.lock` (gitignored; `fcntl.flock`), held across each command that changes items
   or the views, from its first read to its last write; re-entrant within a process, and taken before the claims lock,
   never while holding it. The hook's sync takes the lock of the checkout the commit happened in.
2. `atomic_write_text`: a unique staging file beside the target (`O_EXCL`), written, synced (F_FULLFSYNC on macOS),
   renamed over the target, directory synced; the file keeps its mode. Every write goes through it.
3. `move` rewrites the item in place and then renames it into its new folder (one `os.replace`), so the item is in one
   folder at every moment; `tidy` moves one a kill left misplaced.

## Done when

A close waits while another session holds the checkout's item lock; a kill while an item moves leaves it in one
folder, which `tidy` then moves home; `work.py` has no `.write_text(`. The `[[verify]]` runs those tests, and
`python3 -m unittest discover -s tools -p 'test_*.py'` passes.

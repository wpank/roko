+++
id = "bug-1f4ca6"
kind = "bug"
title = "A read-only view run in a directory without .roko creates .roko/runtime/roko.lock: taking the shared workspace lock creates the lock file and its directories"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-cli/commands"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "fe9e0ba70"
source = "found while fixing bug-7dc3ef (round 4 wave 2, work/r4-retention, 2026-12-30)"
discovered_from = "item:bug-7dc3ef"
anchors = ["crates/roko-cli/src/serve_client.rs::read_lock_unless_served", "crates/roko-cli/src/workspace_lock.rs"]
links = { depends_on = [], blocks = [], related = ["bug-7dc3ef", "bug-399240"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn a_view_in_a_directory_without_roko_creates_none' crates/roko-cli/ && cargo test -p roko-cli a_view_in_a_directory_without_roko_creates_none"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T22:42:03Z"
commit = "fe9e0ba70"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "fe9e0ba70: acquire_workspace_lock_shared (workspace_lock.rs) opens the lock file without creating it and holds nothing where there is none; the writers under the shared lock (roko learn rollback, probes clear, loops, experiments create/conclude; roko research search) take acquire_workspace_lock_shared_to_write, which creates it. a_view_in_a_directory_without_roko_creates_none (cli_fallback.rs) runs status, plan list, plan status, show, learn all/efficiency/episodes, knowledge stats and research list in an empty directory: red on main (roko status left .roko/runtime/roko.lock), green now; a_reader_creates_no_lock_file covers both locks. The branch binary leaves fourteen views run in empty directories empty; the full roko-cli suite passes (4425 passed)."
+++

## Problem

`roko status` run in a directory that has no `.roko` creates one: afterwards the directory holds
`.roko/runtime/roko.lock`. The view takes the shared workspace lock (`read_lock_unless_served` in
`crates/roko-cli/src/serve_client.rs`, through `crates/roko-cli/src/workspace_lock.rs`), and taking it creates
the lock file and the directories above it first. Seen on work/r4-retention (2026-12-30) with the branch binary:
`roko status --workdir <empty dir>` printed its view, exit 0, and left `.roko/runtime/roko.lock`.

## Why it matters

A view must never write (bug-399240's rule, bug-7dc3ef): someone who inspects a copy, or a directory that is not
a roko workspace, finds a `.roko` there afterwards. bug-7dc3ef removed the other writer, the daily log file that
every command created at startup.

## Where

`crates/roko-cli/src/serve_client.rs::read_lock_unless_served`, `crates/roko-cli/src/workspace_lock.rs`.

## Plan

A shared (read) lock on a workspace whose `.roko/runtime/` does not exist has nothing to protect: skip it, or
open the lock file without creating it and go on unlocked when it is missing. Writers keep creating it.

## Done when

The `[[verify]]` passes: a view in a directory without `.roko` leaves it without one.

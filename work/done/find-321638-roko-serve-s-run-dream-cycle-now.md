+++
id = "find-321638"
kind = "finding"
title = "roko-serve's run_dream_cycle_now lost its route and has no caller"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-serve/dreams"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "65261baf1"
source = "audit orphans ORPH-24 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/orphans.md#ORPH-24"
anchors = ["crates/roko-serve/src/dreams.rs::start_dream_loop"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqw 'run_dream_cycle_now' crates/ && cargo test -p roko-serve --lib dreams"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T16:59:21Z"
commit = "65261baf1"
forced = false
evidence = "65261baf1: deleted roko-serve src/dreams.rs run_dream_cycle_now and its doc: 20 lines out of crates/. Re-checked at 6cc95ee07: rg -n -w run_dream_cycle_now over crates and apps found only the definition (its route went in 009304de3). build_dream_cycle and restore_last_dream_at keep one caller each, start_dream_loop. rcargo check --workspace --all-targets: 0 warnings; rcargo test -p roko-serve --lib dreams: 8 passed."
+++

## Problem

`crates/roko-serve/src/dreams.rs::run_dream_cycle_now` ("run one dream cycle immediately") has no caller:
`rg -n -w run_dream_cycle_now crates apps` finds only its definition. Its route went in 009304de3 (round 3's sweep)
(orphans audit ORPH-24). The other two pub fns of the file have callers (`start_dream_loop`: daemon.rs;
`load_latest_dream_report`: its own loop and tests).

## Why it matters

Goal `tooling`: a public "run a dream now" entry point that nothing calls invites wiring it back for the wrong reason.

## Where

`crates/roko-serve/src/dreams.rs`.

## Plan

Delete it. `build_dream_cycle` and `restore_last_dream_at` then have one caller each, `start_dream_loop`; they stay
as named steps, which keeps the loop readable.

## Done when

The `[[verify]]` passes and roko-serve's dreams tests pass.

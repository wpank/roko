+++
id = "bug-bf2574"
kind = "bug"
title = "dev.sh's race pipeline runs roko run with --no-replan, a flag roko run doesn't have, so its first step fails (REPO-08)"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["scripts"]
created = 2026-12-14
updated = 2026-12-15
last_verified = 2026-12-15
last_verified_rev = "8f04297aa"
source = "the refactor round's audits (tmp/refactor-2026-12-09/audit/), re-checked on main 0e1f86c01 on 2026-12-14"
discovered_from = "agent:team-lead (refactor round 2026-12-09)"
anchors = ["dev.sh"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -q -e '--no-replan' dev.sh"

[closed]
at = 2026-12-15
at_ts = "2026-12-15T13:09:33Z"
commit = "8f04297aa"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-15T12:26:07Z"
forced = false
evidence = "dev.sh race pipeline: the naive step runs roko run with --no-cascade (a flag roko run has; replanning is gone from the Graph path) against the routed run; gate pipeline text says retry with feedback; prd tombstone deleted; workspace init is roko --repo ws init ws (init ignores --repo, filed bug-173d28). Verify passes (no --no-replan in dev.sh). Every roko command line dev.sh builds ran or parsed against this branch build with a scratch HOME (run ... --no-replan --help exits 2, run ... --no-cascade --help exits 0); dev.sh help, pipeline list, every pipeline --dry-run and the no-model commands ran; the race first step ran with the fake agent."
+++

## Problem

`dev.sh` (near line 1733) has a step "Naive run (--no-replan)" that runs `roko run "$prompt" --no-replan`. `roko run`
has no `--no-replan` flag (rg finds none in crates/roko-cli/src), so clap refuses the command and the pipeline's first
step fails.

## Why it matters

Goal tooling. A documented developer pipeline that can't run.

## Plan

Drop the flag (replanning is gone from the Graph path) or delete the race pipeline if nothing else uses it; run the
pipeline's first step to show it starts.

## Done when

`! grep -q -e '--no-replan' dev.sh` and the pipeline's first step runs.

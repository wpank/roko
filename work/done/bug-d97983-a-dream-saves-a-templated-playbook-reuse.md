+++
id = "bug-d97983"
kind = "bug"
title = "A dream saves a templated playbook ('reuse the successful cluster pattern') into the store the prompt's playbook reader loads, so a prompt can show it"
status = "done"
triage = "verified"
severity = "p2"
goal = "learning"
size = "S"
subsystem = ["roko-dreams/cycle"]
created = 2026-12-28
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "aa7f45154"
source = "bug-7e0556 worker, round 3 (2026-12-28)"
discovered_from = "bug-7e0556"
anchors = ["crates/roko-dreams/src/cycle.rs::build_playbook", "crates/roko-cli/src/dispatch/prompt_builder.rs::collect_playbooks_cached"]
links = { depends_on = [], blocks = [], related = ["bug-7e0556"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn a_dream_saves_no_templated_playbook' crates/roko-dreams/src && cargo test -p roko-dreams --lib a_dream_saves_no_templated_playbook"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T15:50:15Z"
commit = "aa7f45154"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-30T13:37:06Z"
forced = false
evidence = "aa7f45154: a dream saves no playbook, as bug-7e0556 made it write only distilled knowledge (the item first option; a dream playbook records no provenance, so the reader could not hold it back). DreamCycle has no playbook store (the argument is gone from its constructor, DreamRunner and roko-serve dream loop); process_cluster keeps the drafted template playbook in the cluster report (DreamClusterReport::playbook), where the cross-domain strategies still use it, and playbooks_created stays 0 (kept because an older binary cannot read a report without it); dream_quality_score loses its playbook term. The roko-dreams README, docs/ARCHITECTURE.md and the docs/v3 dream pages now say a dream writes no playbook. Red first: a_dream_saves_no_templated_playbook (four passes of one cluster, a review model answering OK.) saw playbooks_created 1 on main; it passes now with nothing under .roko/learn/playbooks/ and the draft in the report; run_clusters_and_writes_report finds the two success clusters drafts in the report. rcargo test: roko-dreams 68 lib and 3 integration passed 0 failed (with roko-core, roko-fs, roko-neuro, roko-learn, roko-gate: 4360 passed 0 failed); roko-serve 17 binaries 1170 passed 0 failed; roko-cli 4426 passed 0 failed (learning_wiring_census 4/4); clippy -D warnings and nightly fmt clean."
+++

## Problem

A dream saves a templated playbook that later prompts can show. When a dream cluster has more than three
successes, `DreamCycle`'s `process_cluster` calls `build_playbook` and saves the result to the playbook store,
`.roko/learn/playbooks/`, the directory the prompt's playbook reader loads (`collect_playbooks`). The playbook is a
template filled with the cluster's ids, model and gate names, with no model content: its goal reads "For task type
<t>, this approach works: reuse the successful cluster pattern.", and its steps "Anchor the work in plan <p> and task
type <t>.", "Use the approach that produced <n> successful episode(s) with model <m>." and "Verify the gates that
stayed green …: <gates>." On L-play's learned arm, a task that shares two topic words with it (its task type, a gate
name) gets it in its prompt.

## Why it matters

Goal `learning`. bug-7e0556 stopped dreams writing such templates into the knowledge store, and prompts withhold a
dream's knowledge until a run confirms it (L-dream's default policy, `loops.toml`). The playbook path is the same
defect through another store: a playbook records no provenance (`roko_learn::playbook::Playbook` has no source
field), so the playbook reader cannot tell a dream's from one a run earned. Related: bug-7e0556.

## Where

- `crates/roko-dreams/src/cycle.rs::build_playbook`, called from `process_cluster` when `success_count > 3`.
- `crates/roko-cli/src/dispatch/prompt_builder.rs::collect_playbooks_cached`, the reader.

## Current state

The dream's playbook knowledge entry, a copy of the playbook at confidence 1.0 and the Persistent tier, is gone
(bug-7e0556); the playbook itself is still saved. `report.playbooks_created` counts it.

## Plan

1. Choose: a dream saves no playbook until something verifies it (keep it in the dream's report), or a playbook
   carries its provenance and the playbook reader withholds a dream's as the knowledge reader does.
2. Test `a_dream_saves_no_templated_playbook` (roko-dreams): a cycle over four passes of one cluster, whose review
   model answers "OK.", leaves the playbook store empty (or every saved playbook marked as a dream's).

## Done when

The `[[verify]]` passes, and no prompt carries a dream's playbook that nothing verified.

## Notes

The dream items are held under dec-e70592; bug-7e0556 was not. Found while fixing bug-7e0556 (round 3, 2026-12-28).

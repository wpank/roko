+++
id = "bug-29f52f"
kind = "bug"
title = "A resumed run's readings come from its first part only: plan status's TIME is the first invocation's run_completed (phase 6: 11m 51s of three parts), and a resume's plan check and live spend are in the event index of its serve run id, which nothing on disk links to the run"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["roko-cli/commands"]
created = 2026-11-13
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "502060c9b"
source = "round v8 lead, on gap-9bfb4e's phase 6 reading (6/6 tasks · 11m 51s · $5.77 · 7/7 checks)"
discovered_from = "agent:team-lead (round v8)"
anchors = ["crates/roko-cli/src/commands/diagnose.rs::RunIndex", "crates/roko-cli/src/commands/diagnose.rs::run_readings", "crates/roko-learn/src/telemetry/records.rs::RunInvocation"]
links = { depends_on = [], blocks = [], related = ["gap-9bfb4e", "gap-1ac9eb", "bug-addd24", "bug-7a62d9"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn a_resumed_runs_time_counts_every_part' crates/roko-cli/src && cargo test -p roko-cli --lib a_resumed_runs_time_counts_every_part"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T15:38:02Z"
commit = "502060c9b"
executor = "claude-agent"
via = "work-batch"
size = "M"
claimed_at = "2026-12-30T13:39:39Z"
forced = false
evidence = "A resumed run TIME is the sum of its parts: each invocation records its run time (RunPart in roko-cli graph_execution/run_manifest.rs ends each part with the run_completed duration_ms) and RunProvenanceManifest::run_time_ms (roko-learn telemetry/manifest.rs) adds them, the running part counted to now. roko plan status and roko diagnose read TIME from it (diagnose.rs run_readings) and read the plan check row from the latest part index (index_run_id). a_resumed_runs_time_counts_every_part was red on main (3/3 tasks 11m 51s for phase 6 shape; no plan check row for a running serve resume) and passes (39m 34s; the row reads checking). Full roko-cli suite 4433 passed; roko-learn, roko-core, roko-serve suites pass."
+++

## Problem

The readings of a resumed run come from its first part only. In round v8, phase 6 (Undertow `p6-the-window`, run
23837ede, three invocations) reads in `roko plan status` (gap-9bfb4e) as `6/6 tasks · 11m 51s · $5.77 · 7/7 checks`:

- **SPENT** and **CHECKS** count the whole run. SPENT comes from the checkpoint's cost ledger. CHECKS comes from the
  run's `attempts.jsonl`, which holds every invocation's tries (inv 1–3).
- **TIME** is 11m 51s, the first invocation's `run_completed.duration_ms` (711416 ms). It comes from the run's event
  index, `.roko/events-by-run/<sha256(23837ede)>.jsonl`, which holds only the first invocation's events. The third
  invocation's events, run_completed 1543382 ms (25m 43s), are in the index of its own run id, ede1f9a7. serve gave
  the resume that id, and nothing on disk links it to the run: the manifest's invocations don't name it
  (gap-1ac9eb). The second invocation's index can't be found at all.
- **The live readings miss the resume too.** While a resume runs, its plan check row (bug-addd24) and its open
  tries' live spend (bug-7a62d9) are in that other index, so `plan status` shows neither.

The design system's §4.8 doesn't yet say what TIME means for a resumed run.

## Why it matters

Goal tooling. The readings should mean the same on every surface, and SPENT and CHECKS already count the whole run.
A TIME that counts one part of it disagrees with them, and probably with Hermes and the portal, which take TIME from
serve's run handle.

## Where

- `crates/roko-cli/src/commands/diagnose.rs::RunIndex` (reads one index, by the checkpoint's run id).
- The run manifest's invocations (`crates/roko-learn/src/telemetry/records.rs::RunInvocation`), which don't name the
  event index a resume writes to (gap-1ac9eb).

## Plan

1. **Agree the definition with portal-v8,** so the web and Hermes match. The lead suggests TIME for a resumed run is
   the sum of its invocations' run times (each part's `run_completed.duration_ms`, and the running part's elapsed
   time so far), which matches SPENT's whole-run sense. Write it into §4.8.
2. **Name each invocation's event index** in the run manifest (with gap-1ac9eb). `RunIndex` then reads every part's
   index: TIME is the sum, and the plan check row comes from the running part. Live spend needs no index since
   bug-80c642 (8aba09b6b): SPENT reads the checkpoint, which holds every part's settled spend and each try's calls.
3. **Name the field on gap-2cd0ec** once the fix records each invocation's run time in the manifest (portal-v8's
   ask, 2026-11-18). serve's `carried_ms` should sum the same field, so the web, Hermes and the terminal read one
   number.

## Done when

A resumed run's TIME counts every part. While a resume runs, its plan check row and live spend show. The `[[verify]]`
is to be written with the fix (no fix this round, the lead's call).

2026-12-22 sweep (main 0fce7fe60): the live spend part is fixed (8aba09b6b, bug-80c642: run_readings reads SPENT from the checkpoint). What remains: TIME is still one index's last run_completed.duration_ms (diagnose.rs run_readings, RunIndex::read reads only the checkpoint run id's index; within one index a resume resets it to the last part), so a resumed run's TIME is not the sum of its parts; a serve resume's plan check row is in the index of its own run id, which RunInvocation (records.rs:1864) still does not name (gap-1ac9eb, gap-2cd0ec open).

2026-12-30 (work/r4-resume-time): fixed with gap-1ac9eb and gap-2cd0ec. Each invocation is a part of the run and
records its run time: the process's run starts a part (`graph_execution::run_manifest::RunPart`) at the instant its
`run_completed.duration_ms` counts from, records it in the manifest with the index its events go to, and ends it with
that same `duration_ms`. `roko plan status` (diagnose.rs `run_readings`) reads TIME from the manifest
(`RunProvenanceManifest::run_time_ms`: the ended parts' run times plus the running part's time since roko accepted it),
and reads the plan check row from the latest part's own index (`index_run_id`), the resume's serve run id. A manifest
written before parts recorded their run time still reads TIME from its latest part's index, as before. §4.8 already
says TIME is the sum of the parts. Test: `a_resumed_runs_time_counts_every_part` (red first: `11m 51s` for phase 6's
shape, now `39m 34s`; the running resume's plan check row was missing).

+++
id = "bug-0e081d"
kind = "bug"
title = "A roko-acp test's learning writes recreate its deleted temp directory: dispatch_failure_after_mark_settles_the_receipt_as_abandoned leaves .tmpXXXX/.roko (learn/, and in a module run episodes.jsonl and learn/cascade-router.json) in TMPDIR"
status = "open"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-acp"]
created = 2026-11-19
updated = 2026-12-09
last_verified = 2026-12-09
source = "roko-recovery's TMPDIR probe of roko-acp's lib tests at c4f45d4eb (round v8, 2026-11-19)"
discovered_from = "agent:roko-recovery (round v8, 2026-11-19)"
anchors = ["crates/roko-acp/src/bridge_events/tests.rs::dispatch_failure_after_mark_settles_the_receipt_as_abandoned", "crates/roko-acp/src/bridge_events/mod.rs::handle_session_prompt", "crates/roko-acp/src/bridge_events/cost.rs::emit_acp_efficiency_event"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = ["bug-234204", "bug-6f70e8", "gap-5f3c21"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "d=$(mktemp -d) && TMPDIR=$d cargo test -p roko-acp --lib -- --exact bridge_events::tests::dispatch_failure_after_mark_settles_the_receipt_as_abandoned && [ -z \"$(ls -A \"$d\")\" ]"
+++

## Problem

roko-acp's `bridge_events::tests::dispatch_failure_after_mark_settles_the_receipt_as_abandoned` runs
`handle_session_prompt` with a `tempfile::tempdir()` as its workdir. The prompt's learning writes go on after the test
returns and its temp directory is deleted, and they create it again: `.tmpXXXX/.roko/learn` is left in TMPDIR. When the
whole module runs, `.roko/episodes.jsonl`, `.roko/learn/cascade-router.json` and their lock files are left too.

Seen on 2026-11-19 at main c4f45d4eb, while looking for the source of bug-234204. Each roko-acp test module ran with
an empty TMPDIR of its own, and only `bridge_events::tests` left anything. Within that module only this test did,
which reproduces alone:

```
TMPDIR=$(mktemp -d) target/debug/deps/roko_acp-<hash> --exact \
  bridge_events::tests::dispatch_failure_after_mark_settles_the_receipt_as_abandoned
```

## Why it matters

Goal tooling. Every run of roko-acp's tests leaves a roko workspace in the temp directory, which other tests can find.
It also shows that `handle_session_prompt` returns before its learning writes settle. A test that drops its directory
right away sees them land after the directory is gone.

## Where

- `crates/roko-acp/src/bridge_events/tests.rs::dispatch_failure_after_mark_settles_the_receipt_as_abandoned`.
- What `handle_session_prompt` leaves running: the episode and router writes of a failed dispatch.

## Plan

1. The test waits for the prompt's background writes before its temp directory goes, or gives them nowhere to land.
2. If `handle_session_prompt` can exit while those writes still run, note it for the ACP server's shutdown.

## Done when

The test, run alone with an empty TMPDIR, leaves nothing there, and the `[[verify]]` passes.

## Notes

2026-12-09 (W2, refactor round): fixed in production. The two writes that outlived the prompt were the efficiency
row (`emit_acp_efficiency_event`, a fire-and-forget blocking task) and the cascade router observation
(`record_cascade_observation`, whose handle was dropped). The test's runtime waited for them at shutdown, after the
test had dropped its temp dir, so they created it again or raced its removal. `handle_session_prompt` now awaits both
(still on blocking threads), and its doc says what a caller can rely on: the episode, experiment receipt, efficiency
row and router observation have landed when it returns. The model-backed work a prompt starts, the episode's
distillation and an opt-in dream, stays detached: plan step 2, filed as gap-5f3c21. roko-serve and roko-cli have the
same class of late write: bug-6f70e8.

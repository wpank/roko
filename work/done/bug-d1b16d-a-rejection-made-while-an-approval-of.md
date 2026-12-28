+++
id = "bug-d1b16d"
kind = "bug"
title = "A rejection made while an approval of the same held effect runs its call records rejected for a call that ran, and the decision record is appended unlocked and unsynced"
status = "done"
triage = "verified"
severity = "p2"
goal = "truth"
size = "S"
subsystem = ["roko-cli/effects"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "fe5c6b124"
source = "audit durability DUR-06 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/durability.md#DUR-06"
anchors = ["crates/roko-cli/src/effects_apply.rs::decide_effect", "crates/roko-cli/src/effects_apply.rs::append_record", "crates/roko-serve/src/runtime.rs::EffectDecisionError"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'append_jsonl_line_sync' crates/roko-cli/src/effects_apply.rs && grep -qw 'InFlight' crates/roko-cli/src/effects_apply.rs && grep -qw 'InFlight' crates/roko-serve/src/routes/effects.rs && grep -rqw 'fn a_rejection_during_an_approval_is_refused' crates/roko-cli/src/ && grep -rqw 'fn a_rejection_after_a_crashed_approval_records_ambiguous' crates/roko-cli/src/ && cargo test -p roko-cli --lib effects_apply::tests"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T14:06:53Z"
commit = "fe5c6b124"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "fe5c6b124: approvals and rejections claim a held effect the same way before deciding, an exclusive fs2 lock on its hold file held until the record is written and the hold removed (decide_effect and claim in crates/roko-cli/src/effects_apply.rs). A decision that finds the lock taken returns the new DecideError::InFlight and records nothing (serve answers 409 through EffectDecisionError::InFlight, roko effects exits 1, and the Hermes plugin effect_decide call already raises any tool error); under the lock the records are read again, so a decision that lost the race to one that just ended is AlreadyDecided. The lock goes with its process, so a crashed decision never blocks the effect: the .applying marker still says an approval started the call, is now synced with its directory before the call runs, and under the lock either decision records ambiguous when it is there. The record is appended with roko_fs::log_rotation::append_jsonl_line_sync (the file lock and sync_data), never rotated. Red first on main effects code with the new tests: a_rejection_during_an_approval_is_refused (the rejection returned Ok, outcome rejected) and a_rejection_after_a_crashed_approval_records_ambiguous (recorded rejected) failed; both pass on fe5c6b124. Checks: roko-cli effects_apply tests 3/3, roko-serve routes::effects and routes::mcp 27/27, run_status_replies 6/6, route_coverage_matrix 5/5; clippy -D warnings on roko-cli and roko-serve and nightly fmt clean; docs/v3 28-CLI and 26-HTTP-API describe the refusal."
+++

## Problem

Rejecting a held effect while an approval of it is still running records `rejected` for a call that ran.
`effects_apply.rs::decide_effect` let only an approval claim the effect (`if decision.approve && !claim(&marker)?`,
the `.applying` marker); a rejection read the records, found none yet, appended `rejected` and removed the hold and the
marker while the approval was still inside `applier.apply(&hold).await`. The approval then appended `applied`. Every
reader takes the first record for an id (`read_records(..).into_iter().find(..)`), so `roko effects`, serve's
`GET /api/effects`, the run views and a chat host all report `rejected` although the call ran.

The decision record was also appended with the unlocked, unsynced `roko_core::io::append_jsonl`, so a power loss
could lose the record of an effect whose call ran, and the `.applying` marker that stops a second run of the call was
not synced either.

## Why it matters

Goal truth: held effects are the human gate on tool calls that act on the outside world (9131), and the record is
what people and hosts read to know what happened. `roko effects approve/reject`, serve's route and a chat host's
`effect_decide` (Hermes) run in different processes and can decide one effect at once; serve's in-process mutex
(`routes/effects.rs::DECISIONS`) does not reach the CLI.

## Where

- `crates/roko-cli/src/effects_apply.rs::decide_effect`, `claim`, `append_record`.
- `crates/roko-cli/src/serve_runtime.rs` (`decide_effect` maps `DecideError` for serve),
  `crates/roko-serve/src/runtime.rs::EffectDecisionError`, `crates/roko-serve/src/routes/effects.rs` (HTTP status).
- `crates/roko-cli/src/commands/effects.rs::decide` (CLI exit code).

## Current state

Found by the round-3 durability audit (DUR-06), re-checked against 552af8dad: as described.

## Plan

1. Approvals and rejections claim the effect the same way before deciding: an exclusive `fs2` lock on its hold file,
   held until the record is written and the hold removed. A decision that finds the claim taken is refused with a new
   `DecideError::InFlight` and appends nothing; under the claim the records are read again, so a decision that lost
   the race to one that just ended is refused as `AlreadyDecided`. The lock goes with its process, so a crashed
   decision never blocks the effect.
2. The `.applying` marker keeps meaning "an approval started the call": an approval creates it, synced with its
   directory, before the call. Under the claim, a marker means that approval crashed: either decision records
   `ambiguous`, and the call never runs again.
3. Append the record with `roko_fs::log_rotation::append_jsonl_line_sync` (the file's lock and `sync_data`), with
   no rotation (`read_records` reads the live file alone).
4. Map `InFlight` to 409 in serve (`EffectDecisionError::InFlight`) and to exit 1 in `roko effects`; the Hermes
   plugin's `effect_decide` call already raises any tool error (`hermes_plugin_roko/decisions.py::answer`).

## Done when

A rejection made while an approval runs the call is refused and records nothing, and `effects.jsonl` holds exactly
one `applied` record; a rejection after a crashed approval records `ambiguous`; the record append is locked and
synced. The `[[verify]]` runs the effects tests (red first: the rejection returned `rejected`).

## Notes

The MCP `effect_decide` reply gains one error case (409, in flight), which the plugin handles like the 409 for a
decided effect. docs/v3/28-CLI.md and 26-HTTP-API.md say so.

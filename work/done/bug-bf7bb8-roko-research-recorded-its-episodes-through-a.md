+++
id = "bug-bf7bb8"
kind = "bug"
title = "roko research recorded its episodes through a copy of the capture helpers that drops the call's start, so every research episode lasted 0 ms (bug-41e2de's shape), and the shared helper credited a model-less capture to the default model"
status = "done"
triage = "verified"
severity = "p2"
size = "S"
subsystem = ["roko-cli/agent_exec"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "a87c31719"
source = "tmp/refactor-2026-12-09/audit/learn.md#LEARN-04"
anchors = ["crates/roko-cli/src/commands/research.rs::record_research_episode", "crates/roko-cli/src/agent_exec.rs::persist_capture_episode_distilled_by", "crates/roko-cli/src/learning_helpers.rs::resolve_capture_model_slug"]
links = { depends_on = [], blocks = [], related = ["bug-41e2de", "bug-232a67"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -q 'fn persist_capture_episode' crates/roko-cli/src/commands/util.rs && grep -q 'fn research_capture_episode_starts_before_it_completes' crates/roko-cli/src/commands/research.rs && grep -q 'fn capture_without_a_model_credits_no_model' crates/roko-cli/src/agent_exec.rs && cargo test -p roko-cli --lib --bin roko -- research_capture_episode_starts_before_it_completes capture_without_a_model_credits_no_model"

[closed]
at = 2026-12-10
at_ts = "2026-12-10T20:36:41Z"
commit = "a87c31719"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "a87c31719 and its follow-up: commands/util.rs's copy of the capture helpers is gone; research.rs reads Utc::now() beside each of its 8 timers and records all 11 calls through agent_exec::persist_capture_episode (record_research_episode), and a capture with no model names none and credits no provider. Red first: the research test failed with 'lasted 0 ms' and capture_without_a_model_credits_no_model with the default model glm-5.1; both pass (roko-cli lib 3723 passed, bin 457 passed)."
+++

## Problem

`roko research` recorded its episodes through a second copy of the capture helpers in the binary
(`commands/util.rs`: `resolved_capture_model`, `capture_provider`, `capture_role`, `capture_task_category`,
`capture_complexity_band`, `build_capture_episode`, `persist_capture_episode`). That copy took no start time and never
called `Episode::set_timing`, so every research episode had `started_at == completed_at`: the zero-length shape
bug-41e2de fixed for plan writing and agent exec, whose copy (`agent_episode.rs`, `agent_exec.rs`) takes the start.
Each of the 11 call sites dropped the result with `let _ =`, so a failure to record was silent. The copy also skipped
what the shared path does: it labelled the episode with the model key as typed (not the API slug), took its provider
from the command name ("claude" made every provider "anthropic"), and recorded no provider-health outcome.

Moving research onto the shared path exposed a second defect there: `resolve_capture_model_slug` replaced a missing
model with `[agent] default_model`, so a capture that ran no model (`roko research search`, a Perplexity Search API
request) would be credited to the default model and its provider. `agent_episode.rs` also guessed `claude-opus-4-6` for
any `claude` command with no model.

## Why it matters

Episodes feed every learning loop, `roko learn episodes` and the dashboards; a research episode's duration was always 0.
Audit finding LEARN-04 (`tmp/refactor-2026-12-09/audit/learn.md`). Related: bug-41e2de.

## Where

- `crates/roko-cli/src/commands/research.rs::record_research_episode`: research's one recording path.
- `crates/roko-cli/src/agent_exec.rs::persist_capture_episode_distilled_by`: the shared capture path.
- `crates/roko-cli/src/learning_helpers.rs::resolve_capture_model_slug`, `crates/roko-cli/src/agent_episode.rs::build_capture_episode`.

## Current state

Fixed on branch work/refactor-learn (refactor round 2026-12-09). Red first: `research_capture_episode_starts_before_it_completes` failed
with "lasted 0 ms" against the util copy, and `capture_without_a_model_credits_no_model` failed with the model
`glm-5.1` (the workspace default) on a model-less capture.

## Plan

1. Delete the util copy and its binary test; research's call sites go through one helper, `record_research_episode`.
   Each call site reads `Utc::now()` beside its `Instant` and passes both (bug-232a67's plan: the start is read, not
   back-computed from the duration); the helper logs a failure to record.
2. A capture with no model names none: no default-model substitution, no `claude-opus-4-6` guess, and no
   provider-health outcome (provider health counts model calls).

## Done when

One definition of `build_capture_episode` and `persist_capture_episode` in roko-cli, and the two tests pass.

## Notes

bug-232a67 (open) filed the research half of this on 2026-10-27, with the ACP dispatch episodes (`roko-acp`'s
`append_acp_episode`); this item fixes the research half and the model-less capture, and bug-232a67 keeps the ACP half.
Research captures still go through `LearningRuntime::record_completed_run` and train the cascade router; that is LEARN-05.

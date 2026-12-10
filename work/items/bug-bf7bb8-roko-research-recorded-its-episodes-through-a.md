+++
id = "bug-bf7bb8"
kind = "bug"
title = "roko research recorded its episodes through a copy of the capture helpers that drops the call's start, so every research episode lasted 0 ms (bug-41e2de's shape), and the shared helper credited a model-less capture to the default model"
status = "open"
triage = "unverified"
severity = "p2"
size = "S"
subsystem = ["roko-cli/agent_exec"]
created = 2026-12-10
updated = 2026-12-10
source = "tmp/refactor-2026-12-09/audit/learn.md#LEARN-04"
anchors = ["crates/roko-cli/src/commands/research.rs::record_research_episode", "crates/roko-cli/src/agent_exec.rs::persist_capture_episode_distilled_by", "crates/roko-cli/src/learning_helpers.rs::resolve_capture_model_slug"]
links = { depends_on = [], blocks = [], related = ["bug-41e2de"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -q 'fn persist_capture_episode' crates/roko-cli/src/commands/util.rs && grep -q 'fn research_episode_lasts_its_call' crates/roko-cli/src/commands/research.rs && grep -q 'fn capture_without_a_model_credits_no_model' crates/roko-cli/src/agent_exec.rs && cargo test -p roko-cli --lib --bin roko -- research_episode_lasts_its_call capture_without_a_model_credits_no_model"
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

Fixed on branch work/refactor-learn (refactor round 2026-12-09). Red first: `research_episode_lasts_its_call` failed
with "lasted 0 ms" against the util copy, and `capture_without_a_model_credits_no_model` failed with the model
`glm-5.1` (the workspace default) on a model-less capture.

## Plan

1. Delete the util copy and its binary test; research's call sites go through one helper, `record_research_episode`,
   which derives the call's start from the `Instant` each call site already holds and logs a failure.
2. A capture with no model names none: no default-model substitution, no `claude-opus-4-6` guess, and no
   provider-health outcome (provider health counts model calls).

## Done when

One definition of `build_capture_episode` and `persist_capture_episode` in roko-cli, and the two tests pass.

## Notes

Research captures still go through `LearningRuntime::record_completed_run` and train the cascade router; that is LEARN-05.

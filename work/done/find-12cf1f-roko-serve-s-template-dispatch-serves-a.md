+++
id = "find-12cf1f"
kind = "finding"
title = "roko serve's template dispatch serves a running prompt experiment's variant that nothing settles since find-c4e0f8"
status = "done"
triage = "verified"
severity = "p3"
goal = "learning"
size = "S"
subsystem = ["roko-serve/templates"]
created = 2026-12-16
updated = 2026-12-17
last_verified = 2026-12-17
last_verified_rev = "bae2e8045"
source = "refactor round 2026-12-09, round 2 (R2-10, closing find-c4e0f8)"
anchors = ["crates/roko-serve/src/dispatch.rs::load_template_experiment_variant", "crates/roko-serve/src/templates.rs::TemplateExperiment"]
links = { depends_on = [], blocks = [], related = ["find-c4e0f8", "find-2b05a1"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE 'TemplateExperiment|load_template_experiment_variant|experiment_variant' crates/roko-serve/src/dispatch.rs crates/roko-serve/src/templates.rs && grep -q 'REMOVED_TEMPLATE_KEYS' crates/roko-serve/src/templates.rs && grep -rqw 'fn scan_loads_both_template_roots_and_reports_validation_errors' crates/roko-serve/src && cargo test -p roko-serve --lib scan_loads_both_template_roots_and_reports_validation_errors"

[closed]
at = 2026-12-17
at_ts = "2026-12-17T12:52:46Z"
commit = "bae2e8045"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-17T10:40:49Z"
forced = false
evidence = "bae2e8045 deletes template experiment selection (the decision is recorded in the item): AgentTemplate::experiment, TemplateExperiment, load_template_experiment_variant, the variant section replacement and the episode experiment_variant tags in crates/roko-serve/src/dispatch.rs and templates.rs, plus roko-compose section_heading_for_name. A file with an [experiment] table loads without it and the load report warns (scan_loads_both_template_roots_and_reports_validation_errors). roko-serve lib 947 passed, roko-compose lib 172 passed, clippy clean."
+++

## Problem

A roko serve agent template can name a prompt experiment (`AgentTemplate::experiment`,
`crates/roko-serve/src/templates.rs::TemplateExperiment`). Its dispatch loads a running experiment's variant from
`.roko/learn/experiments.json` (`load_template_experiment_variant`, `crates/roko-serve/src/dispatch.rs`), puts the
variant's section in the system prompt and tags the episode with `experiment_variant`. Since find-c4e0f8 nothing
settles that trial: serve's feedback loop (`feedback.rs`) used to record the external reaction to the template's
action as the variant's outcome, and no longer does, because a reaction is no settled verdict. So a template
experiment serves variants whose outcome nothing measures.

## Why it matters

A feature-shaped no-op, as find-2b05a1 was for model experiments: whoever sets `experiment` on a template expects it
to conclude. Goal: learning.

## Where

`crates/roko-serve/src/dispatch.rs` (`TemplateAgentDispatcher::dispatch`, `load_template_experiment_variant`,
`TemplateExperimentVariant`, `build_template_system_prompt`), `crates/roko-serve/src/templates.rs`
(`TemplateExperiment`), the template docs.

## Current state

Unchanged by find-c4e0f8, which stopped the writes only (the lead's scope for that item: minimal edits in serve).

## Plan

A decision (the lead, or Will for roko serve): delete template experiments (the `experiment` key of a template file
then needs a removed-keys entry, or a warning on load), or run a template dispatch whose outcome should count as a
Graph task, where a verdict settles the trial.

## Done when

The decision is recorded here and the code follows it.

## Decision

2026-12-17 (R2-16, the lead's choice between the two the item offered): delete template experiment selection.
`AgentTemplate::experiment`, `TemplateExperiment` and its validation, `load_template_experiment_variant`,
`TemplateExperimentVariant`, the variant section replacement in `build_template_system_prompt`, the episode's
`experiment_variant` tags and `WebhookEpisodeMetadata` (which carried only them) are gone, and so is roko-compose's
`section_heading_for_name`, whose last caller this was. A template serves its own system prompt. A template file that
still has an `[experiment]` table loads without it, and the load report says so (`TemplateLoadReport::warnings`,
logged at startup). Running a template dispatch as a Graph task, so a verdict could settle a trial, was not taken:
nothing asks for it.


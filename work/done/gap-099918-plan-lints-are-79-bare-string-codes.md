+++
id = "gap-099918"
kind = "gap"
title = "Plan lints are ~79 bare string codes across five validation layers stitched together with string filters; no rule registry"
status = "done"
triage = "verified"
severity = "p2"
size = "M"
subsystem = ["roko-cli/plan_validate"]
created = 2026-12-09
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "ef37dc66e"
source = "tmp/refactor-2026-12-09/audit/cli-plan.md#PLAN-09"
discovered_from = "audit:tmp/refactor-2026-12-09/audit/cli-plan.md"
anchors = ["crates/roko-cli/src/plan_validate.rs::validate_tasks_text", "crates/roko-cli/src/plan_policy.rs::PlanPolicyViolation", "crates/roko-cli/src/plan_authoring.rs::validate_plan_source", "crates/roko-cli/src/runner/plan_loader.rs::load_plan"]
parent = "spec-9a3131"
links = { depends_on = [], blocks = [], related = ["bug-562507"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test -f crates/roko-cli/src/plan_rules.rs && ! grep -rqE '== \"PLAN_|matches!\\(issue\\.code' crates/roko-cli/src/plan_validate.rs crates/roko-cli/src/plan_authoring.rs crates/roko-cli/src/plan_policy.rs && grep -rqw 'fn every_emitted_rule_is_registered' crates/roko-cli/src && cargo test -p roko-cli --lib every_emitted_rule_is_registered"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T19:03:12Z"
commit = "ef37dc66e"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "M"
claimed_at = "2026-12-16T18:23:59Z"
forced = false
evidence = "ef37dc66e: crates/roko-cli/src/plan_rules.rs holds every rule (92 in ALL, roko-gate ACCEPT_001..012 included) with severity, layer, blocks_run, lint_reports_as and checks_saved_file; plan_validate emits through Diagnostic::new(&rules::X), PlanPolicyViolation holds rule: &PlanRule, is_advisory_code is gone and the string filters are rule properties; docs/v3/28-CLI.md lists the rules. cargo test -p roko-cli --lib every_emitted_rule_is_registered passes (with no_rule_id_is_spelled_outside_the_registry, rule_properties_say_what_the_special_cases_were, the_cli_docs_list_every_rule); the verify static part passes."
+++

## Problem

"Is this plan runnable?" is answered by five validation layers that share no rule list: task_parser's own
validators (schema, structure, capabilities), plan_validate's 54 `PLAN_0NN` rules, plan_policy's ~25 named codes
(`PLAN_BUDGET_*`, `PLAN_CONTEXT_*`, `PLAN_VERIFY_*`, `PLAN_TIER_SIZE`, `PLAN_CONCURRENT_OVERLAP`,
`PLAN_ARTIFACT_MISSING`), the runner's plan loader (`runner/plan_loader.rs`, which fails fast on every non-advisory
policy code) and authoring (`plan_authoring::validate_plan_source`, which adds `PLAN_PARSE`). Codes are bare string
literals (`rule_id: "PLAN_052".to_string()`), severity is decided at each call site, and the layers are stitched
together with string filters:

- `PlanChecks::plan` (plan_validate.rs) skips `PLAN_CONTEXT_MISSING` (the file-reference pass reports the same
  paths as PLAN_030/031 warnings) and `PLAN_ARTIFACT_MISSING` (the text in hand is the tasks.toml);
- `validate_plan_source` adds `PLAN_CONTEXT_MISSING` back as an error, because the runner fails on it;
- the planner (plan_generate/pipeline.rs) drops `PLAN_ARTIFACT_MISSING` from its own `validate_plan_context` call;
- `plan_policy::is_advisory` keys on `code == "PLAN_CONCURRENT_OVERLAP"`; `commands/plan.rs` filters `"PLAN_045"`;
  validation drops `PLAN_TIER_SIZE` and re-adds it when a task deletes files.

## Why it matters

The lint, the editor save and the runner preflight can disagree about one file (bug-562507 was one such
disagreement); a new rule needs a free number found by grep; consumers key behaviour on strings nothing checks;
`docs/` names 4 of ~79 codes.

## Where

`crates/roko-cli/src/plan_validate.rs` (`PlanChecks::plan`, `validate_tasks_text`), `crates/roko-cli/src/plan_policy.rs`
(`PlanPolicyViolation`, `is_advisory`), `crates/roko-cli/src/plan_authoring.rs::validate_plan_source`,
`crates/roko-cli/src/runner/plan_loader.rs::load_plan`, `crates/roko-cli/src/plan_generate/pipeline.rs`
(`validate_and_fix_generated_plan`).

## Plan

1. One table, `plan_rules.rs` beside plan_validate: `pub struct PlanRule { id: &'static str, severity: Severity,
   blocks_run: bool, summary: &'static str }` and a `pub const` per rule (`PLAN_052`, ..., `PLAN_CONTEXT_MISSING`),
   collected in `ALL`. Keep the id strings byte-identical: `rule_id` is in serve JSON (`PlanSourceReport`,
   `PlanValidationDto`) and `plan validate --json`.
2. Emit through the table: `Diagnostic::new(&rules::PLAN_052, plan_id, task_id, message)` takes the severity from the
   rule (call sites that pick a severity by case keep a `with_severity`). plan_policy returns `&'static PlanRule`
   instead of a `&'static str` code; `is_advisory` becomes `!rule.blocks_run`.
3. One answer to "runnable": a `validate_plan(plan_dir, text, workdir) -> Vec<Diagnostic>` that every layer calls;
   the lint shows all, authoring and the runner preflight refuse on `blocks_run`. The PLAN_CONTEXT_MISSING and
   PLAN_ARTIFACT_MISSING special cases become properties of the rules (`duplicates: Some(&PLAN_031)`,
   `checks_saved_file: true`) instead of filters.
4. A test collects every rule id emitted across plan_validate's and plan_policy's fixtures and asserts each is in
   `ALL`; another asserts no `"PLAN_` literal remains outside `plan_rules.rs`
   (`rg -n '"PLAN_[0-9A-Z_]+"' crates/roko-cli/src -g '!plan_rules.rs'`, tests excluded). Generate the docs/v3 lint
   table from `ALL`.

## Done when

`rg -n '== "PLAN_|"PLAN_[0-9A-Z_]+" =>' crates/roko-cli/src` finds only plan_rules.rs and tests; the
membership test passes; `plan validate --json` output is byte-identical on the plan_validate fixtures.

## Notes

Found by the 2026-12-09 refactor audit (tmp/refactor-2026-12-09/audit/cli-plan.md, PLAN-09). bug-562507 gave
plan_validate one per-plan entry point (`validate_plan_text`/`PlanChecks::plan`) that the dir lint and authoring
share, which is where step 3 starts. plan_validate.rs is compiled twice (lib + `include!` in
tests/plan_validation.rs, PLAN-05): a new module it uses must be reachable as `roko_cli::...`.

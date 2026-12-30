+++
id = "gap-fc9855"
kind = "gap"
title = "No view says when a run's spend includes calls counted at the fallback rate (priced_as)"
status = "done"
triage = "verified"
severity = "p3"
goal = "truth"
size = "S"
subsystem = ["roko-cli/status"]
created = 2026-12-28
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "a8b5dd65f"
source = "work/r3-spend-pricing worker, 2026-12-28 (SL-02 follow-up)"
discovered_from = "bug-8793bc"
anchors = ["crates/roko-learn/src/costs_log.rs::estimated_cost", "crates/roko-cli/src/commands/status.rs::push_costs"]
links = { depends_on = [], blocks = [], related = ["bug-8793bc", "gap-288e38"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn every_view_marks_a_spend_that_holds_estimates' crates/roko-cli/src && grep -rqw 'fn status_marks_a_spend_that_holds_estimates' crates/roko-cli/src && grep -rqw 'fn run_summary_names_the_rates_that_estimated_its_spend' crates/roko-serve/src && grep -qw 'withSpendEstimate' apps/portal/src/lib/runCard.ts && cargo test -p roko-cli --lib -- every_view_marks_a_spend_that_holds_estimates status_marks_a_spend_that_holds_estimates diagnose_says_when_the_spend_holds_estimates && cargo test -p roko-serve --lib run_summary_names_the_rates_that_estimated_its_spend"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T15:54:23Z"
commit = "a8b5dd65f"
executor = "claude-agent"
via = "manual"
size = "S"
claimed_at = "2026-12-30T13:36:06Z"
forced = false
evidence = "a8b5dd65f: SPENT says when a run spend holds estimates at the fallback rate, its number unchanged (design system 4.8). roko-learn CostsLog::fallback_cost sums the part counted at the fallback rate and costs_log::run_priced_as names a run estimated rates from the cost rows keyed by its attempts. roko status --details adds At fallback rates: $X of the total, for models with no price; roko status marks such a run spend with * and one note under the runs names the rates (--json: priced_as per run); roko plan status and roko diagnose add a note under the readings and the header (diagnose --json: spent_priced_as); serve run summary and MCP run_status add cost_priced_as (additive; run_status_replies key list and docs/v3/26-HTTP-API.md updated); the portal plan page reads it from the run summary and withSpendEstimate marks SPENT note and label. Tests (the added verify): every_view_marks_a_spend_that_holds_estimates (plan status, roko status and diagnose on one run, SPENT the same with and without the estimate), status_marks_a_spend_that_holds_estimates, diagnose_says_when_the_spend_holds_estimates, run_summary_names_the_rates_that_estimated_its_spend, plus the_log_tells_estimates_at_the_fallback_rate_apart and the portal withSpendEstimate vitest. roko-cli lib 3644, bin 424 and nine view integration files pass; roko-serve lib 968 and run_status_replies 6 pass; portal vitest 789 and tsc pass; clippy -D warnings clean."
+++

## Problem

Since bug-8793bc (SL-02) a call on a model with no price is counted at the fallback rate (the priciest model the
price snapshot knows), and its cost row names that model in `priced_as`, so a view can say the cost is an
estimate. No view reads it yet: `roko status` shows "Estimated" only for usage no provider reported
(`CostsLog::estimated_cost`, `cost_source = estimated`), and `roko show costs`, `roko plan status`, serve's run
summary, the portal and the Hermes plugin show the fallback estimate as a plain cost.

## Why it matters

A run on a local or new model can read many times dearer than it was (Fable's $10/$50 per million tokens), with
nothing on screen saying why.

## Where

- `crates/roko-learn/src/costs_log.rs` (a sum of the rows with `priced_as`, beside `estimated_cost`)
- `crates/roko-cli/src/commands/status.rs::push_costs`, `crates/roko-cli/src/commands/show.rs`
- serve's run summary and the portal's spend reading (`apps/portal/src/lib/runReadings.ts`), which keep SPENT's
  one definition (the design system's §4.8): mark it, do not change what it counts.

## Plan

1. `CostsLog::fallback_cost()`: the part of the total counted at the fallback rate.
2. `roko status`: a line "At fallback rates: $X of the total, for models with no price", as "Estimated" is shown.
3. The run views: mark a run whose spend includes fallback-priced calls.

## Done when

`roko status` and the run views say when spend includes fallback estimates; SPENT's value is unchanged.

+++
id = "q-8d9d27"
kind = "question"
title = "Should roko serve's provider probe (POST /api/providers/{id}/test) be refused on a day whose spend reached [budget] max_daily_usd, as every other paid path is?"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-serve/routes"]
created = 2026-12-28
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "37fd9e706"
source = "r3-cost-accounting: gap-48fca4 (2026-12-28)"
discovered_from = "item:gap-48fca4"
anchors = ["crates/roko-serve/src/routes/providers.rs::test_provider"]
links = { depends_on = [], blocks = [], related = ["gap-48fca4", "bug-219ca7"], supersedes = [], duplicate_of = "" }

[closed]
at = 2026-12-30
at_ts = "2026-12-30T10:28:12Z"
commit = "37fd9e706"
forced = false
evidence = "Will decided 2026-12-29: option 2, let the provider probe run on a spent day with its cost counted (today's behaviour); nothing changes in code"
+++

## Problem

`POST /api/providers/{id}/test` (roko serve's provider probe, `crates/roko-serve/src/routes/providers.rs::test_provider`)
sends one small live request to a provider. Since gap-48fca4 the probe writes its cost row (role `probe`) to
`.roko/learn/costs.jsonl`, so the day's spend counts it. It is not refused once the day's spend has reached
`[budget] max_daily_usd`: every other paid path is (plan runs, chat, ACP, research, plan writing, the vision loop,
serve's dispatch and MCP tools, the per-agent sidecar), and dream cycles and distillation are skipped.

## Why this needs Will

gap-48fca4's plan said to decide with Will whether an operator's probe should run on a spent day.

1. **Refuse it, as every other paid path is.** The ceiling means what it says: nothing paid runs on a spent day.
   An operator who wants to check a provider after the ceiling must raise it or wait for the UTC day to turn. The
   refusal names the stop, and the probe never calls the provider (so it does not count as a provider failure).
2. **Let it run, counted (today's behaviour).** A probe is a handful of tokens an operator asks for by hand, often
   to find out why runs fail; refusing it would hide whether the provider works exactly when the operator needs
   to know. It can overshoot the ceiling by its own cost.

An unpriced model's probe (cost $0 with tokens) is recorded as unpriced, which makes the day's spend unknown and
refuses the next paid call under a ceiling, as chat's unpriced turns do. That holds under either option.

## Where

`crates/roko-serve/src/routes/providers.rs::test_provider` and `record_probe_spend`; the precedent for a refusal is
`refuse_spent_day` in `crates/roko-serve/src/routes/mcp.rs`.

## Done when

Will picks an option; under option 1, a test that a spent day refuses the probe before its provider is called.

Decided (Will, 2026-12-29, "Let it run, counted"): option 2. The provider probe keeps running on a spent day and its cost row counts toward the day, as today; an operator checking a provider is not refused by the daily ceiling. Nothing changes in code.

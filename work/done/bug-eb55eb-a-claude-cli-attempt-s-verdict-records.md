+++
id = "bug-eb55eb"
kind = "bug"
title = "A Claude CLI attempt's verdict records its cost as source unknown with no API-equivalent, and /api/models gives claude-sonnet-4-6 no cache-write price, so estimates miss most of a CLI attempt's cost"
status = "done"
triage = "verified"
severity = "p3"
goal = "visibility"
size = "S"
subsystem = ["roko-cli/graph_task_dispatch", "roko-agent/claude_cli"]
created = 2026-10-17
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "36e650033"
source = "round-v6-dogfood-will#R4-3"
discovered_from = "agent:dogfood-will (round v6 run 4, 2026-10-17)"
anchors = ["crates/roko-cli/src/graph_task_dispatch/attempt.rs::price_at_snapshot", "crates/roko-agent/src/claude_cli_agent.rs::ClaudeCliAgent", "crates/roko-core/src/config/provider.rs::ModelProfile", "crates/roko-core/src/config/model_registry.rs::EffectiveRates", "crates/roko-serve/src/routes/providers.rs::ModelInfo"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = ["gap-ceffb3"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn cli_attempt_cost_is_priced_and_sourced' crates/roko-cli/ && cargo test -p roko-cli cli_attempt_cost_is_priced_and_sourced"

[[verify]]
command = "grep -rqw 'fn list_models_serves_cache_write_rates' crates/roko-serve/src && cargo test -p roko-serve --lib list_models_serves_cache_write_rates"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T15:52:16Z"
commit = "36e650033"
executor = "claude-agent"
via = "manual"
size = "S"
claimed_at = "2026-12-30T13:36:30Z"
forced = false
evidence = "36e650033: the remaining half no longer holds after the fallback price. A Claude CLI attempt on a model the snapshot does not list keeps its usage source cli_usage (bug-c67afc), its cost row is priced at the CLI figure with no priced_as (a CLI agent figure stands, so the fallback rate never applies to it), and only its API-equivalent figures stay unknown, as they must (cli_attempt_on_an_unlisted_model_keeps_its_cost_source). Round 3 (work/r3-cost-accounting) did the /api/models half, which list_models_serves_cache_write_rates checks. Added cli_attempt_cost_is_priced_and_sourced, the first verify: run 4 attempt (claude-sonnet-4-6; 4 in, 4,334 out, 41,276 cache-read, 23,178 one-hour cache-write tokens; 0.2165 USD by the CLI) settles with source cli_usage, vendor 0.2165, and an API-equivalent of 0.2165 at the built-in snapshot prices-2026-10-27 with cache writes at the 1-hour rate. It passes on main code (the fix was bug-c67afc and the dated snapshot), so it pins the behaviour. rcargo test -p roko-cli --lib: 3644 passed, 8 ignored; roko-serve lib (incl. list_models_serves_cache_write_rates) 968 passed."
+++

## Problem

A Claude CLI attempt's verdict records its cost with no known source, although the model is priced. Any estimate
drawn from roko's price table also misses most of what such an attempt costs.

Round v6 dogfood run 4 (2026-10-17, roko b2970cb12) pinned pocket-synth's SVF task to the top rung (claude-sonnet-4-6
through the Claude CLI). The run is `graph-svf-g4-4624823f-…`; it passed first try in 3 turns and 61 s.
- **The verdict's cost:** `billed_usd: null`, `api_equiv_usd: null`, `price_snapshot_id: null`,
  `vendor_usd: 0.2165`, `source: "unknown"`. `costs.jsonl` matches: `cost_usd 0.2165`, `api_equiv_usd null`,
  `cost_source "unknown"`.
- **The price table:** `GET /api/models` prices claude-sonnet-4-6 at $3.00 / $15.00 per M, with cache reads at
  $0.30 (`priced_by: "builtin"`). It has no cache-write price.
- **The usage:** 4 input, 4,334 output, 41,276 cache-read and 23,178 one-hour cache-write tokens. At Anthropic's
  prices that is $0.000 + $0.065 + $0.012 + $0.139 (1-hour writes at 2× input) = $0.2165, exactly what the CLI
  reported. The cache writes are 64% of the cost.
- **What a table estimate gives:** without a cache-write price, an estimate gets $0.08 for this attempt. The Hermes
  plugin's Receipt prices cache writes at 1.25× input (the 5-minute rate) and gets $0.16 (`rundata.py::_top_rung_cost`).

## Why it matters

Goals `visibility` and `truth`: the top rung's cost is the comparison the pitch rests on ("cheap first saves X against
the top rung"). A verdict whose cost source is "unknown" can't back that claim. A price table without cache-write rates
makes every "what would top cost" estimate low for a CLI rung that writes a 1-hour cache, as Claude Code does.
Related: gap-ceffb3 (no dated price snapshot covers claude-sonnet-4-6).

## Where

- The CLI attempt's cost settlement, which keeps the CLI's `total_cost_usd` as `vendor_usd` and leaves
  `api_equiv_usd` and `source` empty: `crates/roko-cli/src/graph_task_dispatch/attempt.rs` (the verdict's `cost`).
  `crates/roko-agent/src/claude_cli_agent.rs` parses the CLI's usage.
- `GET /api/models`, effective prices: `crates/roko-serve/src/routes/` (the models route). The model profile has
  `cost_cache_write_per_m` (`crates/roko-core/src/config/provider.rs::ModelProfile`), but the built-in claude-sonnet-4-6
  entry sets none, and nothing distinguishes 5-minute from 1-hour writes.

## Current state

- The run total (`$0.22`) and serve's summary (`cost_usd 0.2165`) count the attempt correctly, from the vendor
  figure. Only the verdict's labels and the price table are wrong.
- Evidence:
  - the run record: `tmp/hermes-roko-v6/dogfood-will/evidence/run4/` (the top run's `attempts.jsonl`, `costs.jsonl`);
  - the price table: `tmp/hermes-roko-v6/dogfood-will/logs/run4-api-models.json`;
  - the finding: `tmp/hermes-roko-v6/findings/dogfood-will.md`, Run 4 (G4).

## Plan

1. For a CLI attempt, compute `api_equiv_usd` from its usage at the model's prices, cache writes included, and label
   the vendor figure `source: "vendor_reported"` rather than "unknown". When the two differ by more than a few
   percent, log both.
2. Give the built-in Anthropic models their cache-write prices (5-minute 1.25×, 1-hour 2× input), and publish them on
   `/api/models` (`cost_cache_write_per_m`, and a 1-hour field or a note), so hosts can estimate a CLI rung correctly.
3. Add the test `cli_attempt_cost_is_priced_and_sourced`: a Claude CLI result with usage and `total_cost_usd`
   settles with `api_equiv_usd` computed from the table and a known `source`.

## Done when

- The `[[verify]]` passes.
- A Claude CLI attempt's verdict carries an API-equivalent cost and a known source.

## Notes

The plugin's Receipt (owned by plugin-runs) should price 1-hour cache writes at 2× input once roko publishes the rate.
Tell its owners when this lands.

Checked 2026-10-27: The item's Current-state section slightly overstates the gap: the raw BUILTIN_PRICING table already has a cache-write price for claude-sonnet-4-6 (since well before this item). The real gap is that EffectiveRates / ModelProfile (what /api/models actually surfaces) don't carry it through, and no 1-hour-vs-5-minute distinction exists anywhere. Worth cross-linking with bug-c67afc, which covers the same price_at_snapshot Unknown-source root cause from a different angle; neither currently lists the other as related.

2026-12-22 sweep at 0fce7fe60: partly fixed. The built-in price snapshot prices-2026-10-27 (1d99577ad) lists claude-sonnet-4-6 with 5-minute and 1-hour cache-write rates, so a Claude CLI attempt on it is priced at the snapshot by the agent and keeps source cli_usage. Still open: GET /api/models (roko-serve routes/providers.rs ModelInfo, built from model_registry::EffectiveRates) publishes no cache-write rate, 5-minute or 1-hour, so a host's estimate of a CLI rung still misses cache writes; a CLI attempt on a model the snapshot does not list still gets source unknown at graph_task_dispatch/attempt.rs:1626 (the same overwrite bug-c67afc tracks); the test cli_attempt_cost_is_priced_and_sourced does not exist.

2026-12-28 (work/r3-cost-accounting): plan step 2's publishing half is done. `GET /api/models` serves
`cost_cache_write_per_m`, the 5-minute rate dispatch prices every cache write at (a price snapshot row's
`cache_write_5m`, a profile's `cost_cache_write_per_m` else 1.25 times its input rate, the built-in table's write
rate), and `cost_cache_write_1h_per_m`, the 1-hour rate Claude Code's print mode writes at, where the rates name one
(a snapshot row's `cache_write_1h`; absent for profile and built-in rates). Both come from
`model_registry::EffectiveRates`, so `plan_estimate` can read them too. The second `[[verify]]`
(`list_models_serves_cache_write_rates`) checks it: claude-sonnet-4-6 from the built-in snapshot at $3.75 and
$6.00. Still open, for the spend worker who owns how an unpriced call is priced (SL-02): a CLI attempt on a model
the snapshot does not list still records source unknown (graph_task_dispatch/attempt.rs, bug-c67afc), and
`cli_attempt_cost_is_priced_and_sourced` does not exist yet.

2026-12-30 (work/r4-acp-pricing): the remaining half no longer holds after the fallback price. A Claude CLI attempt
on a model the price snapshot does not list keeps its usage's source, `cli_usage`, since bug-c67afc; its cost row is
priced at the CLI's own figure and names no `priced_as` (a CLI agent's figure stands, so the fallback rate never
applies to it); only its API-equivalent figures stay unknown, as they must with no row for the model
(`cli_attempt_on_an_unlisted_model_keeps_its_cost_source`). Added the test the first `[[verify]]` names,
`cli_attempt_cost_is_priced_and_sourced`: run 4's attempt (claude-sonnet-4-6; 4 input, 4,334 output, 41,276
cache-read and 23,178 one-hour cache-write tokens; $0.2165 by the CLI) settles with source `cli_usage`, vendor
$0.2165, and an API-equivalent of $0.2165 at the built-in snapshot, cache writes at its 1-hour rate. It passes on
main's code: the fix was bug-c67afc's and the dated snapshot's, so the test pins it.

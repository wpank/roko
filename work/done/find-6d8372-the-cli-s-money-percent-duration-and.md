+++
id = "find-6d8372"
kind = "finding"
title = "The CLI's money, percent, duration and truncate formatters are written several times with different results (show.rs, dashboard.rs, diagnose.rs, term_style.rs)"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-cli/commands"]
created = 2026-12-09
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "a5f1b8207"
source = "audit agent-cmd CMD-18 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RC3 (commands)"
anchors = ["crates/roko-cli/src/commands/show.rs", "crates/roko-cli/src/commands/dashboard.rs", "crates/roko-cli/src/term_style.rs::truncate"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE 'fn (format_percent|format_cost|format_currency|format_duration_ms)[(]' crates/roko-cli/src/commands && cargo test -p roko-cli --lib percents_counts_and_milliseconds_read_one_way"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T16:22:39Z"
commit = "d9f377879"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-16T15:15:20Z"
forced = false
evidence = "d9f377879: term_style gains percent, count and duration_ms beside money, duration and truncate; show.rs, dashboard.rs and diagnose.rs drop their copies (rg -n 'fn (format_percent|format_cost|format_currency|format_duration_ms)' crates/roko-cli/src/commands is empty) and their tests read the shared format. The TUI copies (tui/display_utils, dashboard_model, views) remain: the item's second step."
+++

## Problem

show.rs `format_percent` and dashboard.rs `format_percent` are byte-identical; show's `format_cost` equals dashboard's `format_currency` (`format!("${value:.4}")`); `format_duration_ms` equals dashboard's `format_duration`. Truncation has three conventions: show.rs ends with a single `.` (reads as a full stop), diagnose.rs with `...`, term_style with `…` measured in display width. `rg -n 'fn (truncate|truncate_str)\b' crates/roko-cli/src` finds 10 definitions; `fn format_duration` 6.

## Why it matters

the terminal views disagree on how money and time look (the v8 design system wants one reading per figure); fixes land in one copy.

## Where

commands/show.rs:1739-1786 (`format_percent`, `format_cost`, `format_count`, `format_duration_ms`, `truncate`), commands/dashboard.rs:162-176 (`format_percent`, `format_currency`, `format_duration`), commands/diagnose.rs:2526-2531 (`truncate`), term_style.rs:557 (`truncate`), tui/display_utils.rs:49 (`truncate`), run.rs:141 (`truncate`), util.rs:1618 (`format_cost_breakdown`)

## Current state

Not done in the 2026-12-09 refactor round (RC3 reached CMD-01..06, 08, 12 and 13 on work/refactor-cmd). Note
that work/refactor-cmd already removed the per-command `--workdir`/`--json` fields, the deprecated commands and
the typed-overrides layer, so line numbers in the audit text below have moved.

## Plan

one `roko_cli::term_style::fmt` (or extend `term_style`) with `usd(f64)`, `percent(f64)`, `duration_ms(f64)`, `count(u64)`, and use `term_style::truncate` everywhere; delete the copies in show.rs, dashboard.rs and diagnose.rs first (CLI), the TUI copies second.

## Done when

`rg -n 'fn (format_percent|format_cost|format_currency|format_duration_ms)\b' crates/roko-cli/src/commands` empty; view snapshot tests updated (show uses insta snapshots under commands/snapshots/).

## Notes

Risk: CLI text changes ripple into integration tests (memory: cli_view_text_needs_integration_tests).
Audit: tmp/refactor-2026-12-09/audit/cli-cmd.md CMD-18 (existing: none   reverses: none).

+++
id = "find-07d60f"
kind = "finding"
title = "About 60 roko-cli output-module tests called a printer and checked nothing, including names that claim truncation, filtering or content"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["roko-cli/output"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "3afc4d5cc"
source = "audit test-quality TQ-06 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/test-quality.md#TQ-06"
anchors = ["crates/roko-cli/src/cli_output.rs", "crates/roko-cli/src/cli_reporter.rs", "crates/roko-cli/src/output_format.rs", "crates/roko-cli/src/run_inline.rs::plain_report", "crates/roko-cli/src/runner/sse_stream.rs::line_for", "crates/roko-cli/src/inline/terminal.rs::inline_wanted", "crates/roko-cli/src/tui/theme.rs"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn quiet_silences_every_line_but_errors' crates/roko-cli/src/ && ! grep -qE 'no_panic|does_not_panic' crates/roko-cli/src/cli_output.rs crates/roko-cli/src/cli_reporter.rs crates/roko-cli/src/output_format.rs && ! grep -rq 'fn print_gate_result' crates/ && cargo test -p roko-cli --lib -- cli_output cli_reporter output_format run_inline sse_stream tui::theme inline::terminal"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T20:04:59Z"
commit = "a186352ab"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "The seven uncalled output_format printers (print_identity, print_cost_prediction, print_cost_actual, print_knowledge_loaded, print_gate_result, print_agent_table, print_replay_timeline) with fmt_tokens, magenta and their 15 tests are gone; output_format::line renders each primitive and the printers print it unchanged. CliOutput prints through one method a test build captures (CliOutput::capturing), and CliReporter prints tables and JSON through it; their 35 no-panic tests became 2 + 8 that assert the quiet contract, each line, column padding and the JSON. run_inline::plain_report, SseStreamClient::line_for and inline::terminal::inline_wanted return their text, and their tests assert it; the theme tests assert colours, modifiers and gradient stops. Red first: 16 breaks (quiet ignored, swapped renderers, padding, table_json gated, glyph, report wording, SSE filter, theme colours and stops, NO_COLOR) each failed their test. Verify static part passes; roko-cli lib 3598 and bin 424 passed, 0 failed."
+++

## Problem

About 60 tests in roko-cli's output modules called a printer and checked nothing, including names that claim
truncation, filtering or content: `cli_output.rs` (24, the `quiet_*_does_not_panic` family), `cli_reporter.rs` (11),
`output_format.rs` (15, `gate_result_fail_long_error_truncates` among them), `run_inline.rs` (`plain_report_success`,
`plain_report_failure`), `runner/sse_stream.rs` (`parse_bulk_event_filtered`, `parse_valid_event_formats`,
`parse_invalid_json_does_not_panic`), `tui/theme.rs` (`style_methods_produce_non_empty`, `gradient_fire_samples`,
`rose_gradient_samples`) and `inline/terminal.rs` (`should_use_inline_respects_no_color`, "can't fully test").

## Why it matters

They inflated the test count and hid that the CLI's output formatting, the user-visible surface, was untested: the
`--quiet` contract of `CliOutput` and `CliReporter`, the plain run report, the SSE line filter, `NO_COLOR` turning
inline output off.

## Where

`crates/roko-cli/src/{cli_output,cli_reporter,output_format,run_inline}.rs`, `runner/sse_stream.rs`,
`tui/theme.rs`, `inline/terminal.rs`.

## Current state

Audit finding TQ-06 (`tmp/refactor-2026-12-09/r4/audit/test-quality.md`), confirmed at c95f4bfc7. Seven of
`output_format.rs`'s printers (`print_identity`, `print_cost_prediction`, `print_cost_actual`,
`print_knowledge_loaded`, `print_gate_result`, `print_agent_table`, `print_replay_timeline`) and `fmt_tokens` and
`magenta`, which only they used, had no caller outside their own tests.

## Plan

- Delete the seven uncalled printers with their tests.
- `output_format::line` renders each primitive's line; the printers print it. `CliOutput` prints those lines through
  one method, which a test build can capture (`CliOutput::capturing`), and `CliReporter` prints its tables and JSON
  through it too. Assert what each call prints, quiet or not.
- Split the text from the printing in `run_inline::plain_report`, `SseStreamClient::line_for` and
  `inline::terminal::inline_wanted` (the environment and the terminal as parameters), and assert it.
- Make the theme tests assert each style's colour and modifiers and the gradients' stops.

## Done when

No test in the three output modules is named `…no_panic`/`…does_not_panic`, `print_gate_result` is gone, and each
remaining test asserts what its name says; the `[[verify]]` passes.

## Notes

MISC-10 (round 1's cli-misc audit) proposes folding `cli_output`, `cli_reporter` and `output_format` into
`term_style`; this change keeps their output byte for byte and leaves that decision open.

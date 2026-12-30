+++
id = "find-76241c"
kind = "finding"
title = "Validators disagree: config validate ignores --json and exits 2 on an invalid file, recipe and plan queue validate exit 1 silently, plan and graph validate have their own shapes (CLI-13)"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["roko-cli"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "52a6d0cf8"
source = "audit cli-consistency CLI-13 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/cli-consistency.md#CLI-13"
anchors = ["crates/roko-cli/src/config_cmd/validate.rs::validate_config", "crates/roko-cli/src/commands/recipe.rs::cmd_recipe", "crates/roko-cli/src/commands/graph.rs::cmd_graph_validate", "crates/roko-cli/src/commands/plan.rs::cmd_plan_queue"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = ["bug-ef9aea", "find-b32ae0"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn validators_report_an_invalid_input_alike' crates/roko-cli/tests/cli_failures.rs && grep -q 'pub struct ConfigValidation' crates/roko-cli/src/config_cmd/validate.rs && cargo test -p roko-cli --test cli_failures validators_report_an_invalid_input_alike"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T19:31:18Z"
commit = "52a6d0cf8"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "config validate returns a ConfigValidation and prints the phase report as it goes, or under --json the report {valid, path, errors, warnings}; it exits 1 when the file is not valid (was 2 plus an error line), and its text is byte-identical to main over 8 roko.toml cases except 1 errors becomes 1 error. recipe and plan queue validate print their findings (were silent), queue and graph validate have a JSON report, plan validate JSON gains valid; a file that does not parse is a finding (exit 1), an input that cannot be read is an error (exit 2); config doctor and config providers validate take the same path. tests/cli_failures.rs validators_report_an_invalid_input_alike runs the five validators on invalid inputs, in text and --json, and passes; config_validate 4 and plan_validate 31 pass; full roko-cli suite 4446 passed, 0 failed. Remainder filed: find-595223 (commands with no JSON form ignore --json)."
+++

## Problem

The `validate` commands answered "is this valid?" five ways. `config validate` ignored `--json` and printed its
phase report as text, and on an invalid file ended `error: config validation failed` with exit 2 (the system-error
code). `recipe validate` and `plan queue validate` exited 1 with nothing on the terminal (their findings went to
tracing; `queue validate --json` printed nothing at all). `graph validate` printed text under `--json`. `plan
validate` had its own JSON (`plans`, `totals`) with no `valid`. A recipe, graph or queue manifest that did not parse
was an error (exit 2), where `config` and `plan validate` reported the same thing as a finding.

## Why it matters

"Is this valid?" is the most scripted question; each validator answered it differently, and `--json`, a global flag,
was accepted and ignored.

## Where

- `crates/roko-cli/src/config_cmd/validate.rs`: `validate_config` returns a `ConfigValidation` (`valid`, `path`,
  `errors`, `warnings`) and prints the phase report as it goes, unless `--json`; `cmd_validate` prints the JSON and
  returns the exit code. `commands/config_cmd.rs` dispatches `config validate` and its two hidden aliases to it.
- `commands/recipe.rs`, `commands/plan.rs` (`QueueCmd::Validate`, `ValidateJson`), `commands/graph.rs`
  (`cmd_graph_validate`).

## Current state

Fixed on branch `work/r4-cli-errors`. Each validator prints its report (text on stdout, or JSON with `valid`, and
`errors` and `warnings`; `plan validate` keeps `plans`/`totals` and gains `valid`), exits 0 when the input is valid
and 1 when it is not, a file that does not parse included, and treats an input it cannot find or read as an error
(exit 2, the error document under `--json`). `config validate`'s text is unchanged byte for byte except
"1 errors" -> "1 error"; its extra `error: config validation failed` line is gone. `plan validate`'s view is
unchanged.

## Plan

Done as above. Not done here: refusing `--json` on commands that have no JSON form (filed separately).

## Done when

The `[[verify]]` passes: the table test in `tests/cli_failures.rs` runs each validator on an invalid input, in text
and under `--json`, and sees its finding, `valid: false` and exit 1.

## Notes

Audit: `tmp/refactor-2026-12-09/r4/audit/cli-consistency.md` CLI-13. No CI step or script runs `config validate`
(checked `.github`, `scripts`, `tools`, `deploy`), so nothing keyed on its old exit 2.

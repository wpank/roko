+++
id = "bug-88325c"
kind = "bug"
title = "roko run --plan takes --json or a stdin that is not a terminal as consent and runs the plan it wrote without asking"
status = "done"
triage = "verified"
severity = "p2"
goal = "truth"
size = "S"
subsystem = ["roko-cli/run"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "debda99d1"
source = "audit cli-consistency CLI-11 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/cli-consistency.md#CLI-11"
anchors = ["crates/roko-cli/src/commands/run_cmd.rs::plan_consent", "crates/roko-cli/src/commands/run_cmd.rs::run_prompt_plan", "crates/roko-cli/src/commands/run_cmd.rs::confirm_plan_run"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn only_yes_or_an_answer_at_a_terminal_runs_the_written_plan' crates/roko-cli/src/commands/run_cmd.rs && grep -qw 'fn run_plan_without_yes_or_a_terminal_keeps_the_plan_and_runs_nothing' crates/roko-cli/tests/graph_plan_callers.rs && cargo test -p roko-cli --bin roko only_yes_or_an_answer_at_a_terminal_runs_the_written_plan && cargo test -p roko-cli --test graph_plan_callers run_plan_without_yes_or_a_terminal_keeps_the_plan_and_runs_nothing"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T18:40:15Z"
commit = "debda99d1"
forced = false
evidence = "debda99d1: consent to run the plan --plan wrote is --yes or an answer at a terminal (run_cmd.rs plan_consent). With --json on a terminal roko asks on stderr and shows the plan there; with no terminal and no --yes it keeps the plan, prints its Next and returns an error to main, exit 2, as config preset does on a missing --yes. The run --help, CLAUDE.md (self-hosting) and docs/v3/28-CLI.md state the rule. Red first: only_yes_or_an_answer_at_a_terminal_runs_the_written_plan failed on 3 rows of the old rule, and run_plan_without_yes_or_a_terminal_keeps_the_plan_and_runs_nothing (mock strategist, null stdin, --json) exited 0 after running the plan. Green: rcargo test -p roko-cli --bin roko 428 passed; graph_plan_callers 4, run_serve_share 1, operator_checkout_clean 2, plan_branch_integration 5, smoke 9, cli_fallback 27, e2e 1 (3 ignored), e2e_domain 0 (4 ignored); clippy -p roko-cli -D warnings and nightly fmt clean."
+++

## Problem

`roko run --plan "<prompt>"` writes a plan, then runs it. Its `--help` and CLAUDE.md say that on a terminal it shows
the plan and asks first, and that `--yes` skips the question. `confirm_plan_run` also skipped the question for
`--json` and for any stdin that is not a terminal (`if yes || cli.json || !roko_cli::stdin_is_tty() { return
Ok(true) }`). So `roko run --plan --json "<prompt>"` on a terminal, or the same command from a script, a CI step or
an agent (no terminal on stdin), started a paid multi-task run that nobody agreed to.

## Why it matters

Spending money is the one thing this question guards. An output format must not count as consent, and a caller
with no terminal is the one that should have to say `--yes`.

## Where

- `crates/roko-cli/src/commands/run_cmd.rs::plan_consent`: who agrees to run the plan `--plan` wrote.
- `crates/roko-cli/src/commands/run_cmd.rs::run_prompt_plan` and `::confirm_plan_run`: asking, and what happens
  without consent.
- `crates/roko-cli/src/main.rs` (`Command::Run`'s help), `CLAUDE.md` ("Self-hosting workflow") and
  `docs/v3/28-CLI.md` (`roko run`): where the rule is written down.

## Current state

Found by the round 4 CLI audit (`tmp/refactor-2026-12-09/r4/audit/cli-consistency.md`, CLI-11, read at
b983bde81) and re-checked at c95f4bfc7: the check dates from 0debf4769, which folded `roko do` into `roko run`.

Callers that could rely on the implicit consent: none found. The CLI integration tests pass `--yes`
(`graph_plan_callers.rs`); `scripts/`, `tools/`, `dev.sh`, `apps/` and roko-serve never run `roko run --plan`;
the ACP bridge runs its `/run` command as `roko run --model <m> "<prompt>"` with no `--plan`; the Hermes plugin
starts runs through MCP `run_prompt` and `plan_run`, not the CLI (checked on its main, release/2026-11-06 and
origin/release/2026-11-18).

## Plan

1. Consent is `--yes`, or a person's answer at a terminal: `plan_consent(yes, stdin_is_terminal)` returns Given,
   Ask or Missing.
2. With `--json` on a terminal roko asks on stderr and shows the plan it asks about there, so stdout stays JSON.
3. With no terminal and no `--yes`, roko keeps the plan, prints "The plan is kept; nothing ran." and its Next
   (`roko run plans/<slug>`), and fails through main's error exit, exit 2, as `roko config preset` does on a
   missing `--yes` (its `bail!` reaches the same exit).
4. State the rule in `--help`, CLAUDE.md and docs/v3.

## Done when

The truth-table test `only_yes_or_an_answer_at_a_terminal_runs_the_written_plan` and the end-to-end test
`run_plan_without_yes_or_a_terminal_keeps_the_plan_and_runs_nothing` (mock strategist, no model called) pass, and
the `[[verify]]` command passes.

## Notes

The exit code matches `roko config preset` because both refusals return an error to `main`. If `main`'s error exit
changes (CLI-07 proposes a typed user error with exit 1), both should move together.

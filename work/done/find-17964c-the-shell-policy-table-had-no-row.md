+++
id = "find-17964c"
kind = "finding"
title = "The shell-policy table had no row, and no stand-in test, for the Gemini CLI, Cursor CLI, Hermes and OpenClaw agents and the sidecar's /message"
status = "done"
triage = "verified"
severity = "p2"
goal = "tooling"
size = "M"
subsystem = ["roko-agent-server"]
created = 2026-12-30
updated = 2026-12-31
last_verified = 2026-12-31
last_verified_rev = "21d84218d"
source = "audit test-quality TQ-10 (refactor round 4, 2026-12-30), part 3"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/test-quality.md#TQ-10"
anchors = ["crates/roko-agent/src/safety/shell_policy_tests.rs", "crates/roko-agent/src/provider/cursor_cli.rs::a_cursor_cli_run_starts_in_its_attempts_checkout", "crates/roko-agent/src/provider/hermes.rs::a_hermes_cli_run_starts_with_roko_s_flags_alone", "crates/roko-cli/tests/agent_serve.rs::the_message_agent_runs_no_command_the_shell_policy_denies"]
links = { depends_on = [], blocks = [], related = ["gap-831b17", "gap-e44df9", "bug-1c8d6f"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn a_cursor_cli_run_starts_in_its_attempts_checkout' crates/roko-agent/src && grep -rqw 'fn a_hermes_cli_run_starts_with_roko_s_flags_alone' crates/roko-agent/src && grep -rqw 'fn the_message_agent_runs_no_command_the_shell_policy_denies' crates/roko-cli/tests && cargo test -p roko-agent --lib -- a_cursor_cli_run_starts_in_its_attempts_checkout a_hermes_cli_run_starts_with_roko_s_flags_alone && cargo test -p roko-cli --test agent_serve the_message_agent_runs_no_command_the_shell_policy_denies"

[closed]
at = 2026-12-31
at_ts = "2026-12-31T00:02:39Z"
commit = "c237bb438"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "shell_policy_tests.rs module doc accounts for every agent path. /message: agent_serve.rs the_message_agent_runs_no_command_the_shell_policy_denies runs all 167 deny rows (16 a turn) through the built roko agent serve with an openai_compat fake; each bash call is an unknown tool (the sidecar API agent has no shell). Cursor CLI: cursor_cli.rs a_cursor_cli_run_starts_in_its_attempts_checkout pins the production argv and cwd through the adapter and a mock ACP server. Hermes: hermes.rs a_hermes_cli_run_starts_with_roko_s_flags_alone pins the adapter argv (--ignore-user-config, no --toolsets or --yolo). Gemini CLI and OpenClaw: existing tests named in the doc. roko-agent suite 2261 passed 0 failed; roko-cli suite 4419 passed 0 failed; clippy clean."
+++

## Problem

The shared shell-policy table (`crates/roko-agent/src/safety/shell_policy_tests.rs`, `shell_policy_cases.txt`) runs
every command through SafetyLayer, the Claude PreToolUse hook, the Codex broker and a CLI launch (roko-acp runs its
bash tool on it too). Five agent paths had no row and nothing in the table's file said why: the Gemini CLI, the
Cursor CLI, Hermes, OpenClaw, and roko-agent-server's `/message`. For the four agents that run their own tools,
nothing pinned how roko starts them either, apart from Gemini's settings tests: no test checked the Cursor CLI's
production launch line, or the arguments the Hermes adapter (not just its one-shot defaults) starts the CLI with.

## Why it matters

TQ-10 (round 4 test-quality audit): a path whose commands escape roko's policy is held only by how it is launched,
so a change to the launch line is a change to the safety boundary and should fail a test.

## Where

- `crates/roko-agent/src/safety/shell_policy_tests.rs`: the module doc now accounts for every path.
- `crates/roko-agent/src/provider/cursor_cli.rs`, `crates/roko-agent/src/provider/hermes.rs`: launch-line tests.
- `crates/roko-cli/tests/agent_serve.rs`: the `/message` row, through the built binary.

## Current state (which applies to each)

- `/message`: on an API model its agent's tools run in roko's tool loop, and the sidecar gives that agent no
  shell at all: `the_message_agent_runs_no_command_the_shell_policy_denies` has the fake model ask for every deny
  row (16 calls to a turn, the loop's ingress ceiling) and checks that each `bash` call comes back as an unknown
  tool and nothing ran. A sidecar that gave its agent a shell would have to refuse them by the policy, and the
  test would say so. On a CLI model it runs as that CLI does.
- Gemini CLI: outside the policy (its own `run_shell_command`); confined by the run's system settings
  (`GEMINI_CLI_SYSTEM_SETTINGS_PATH`: `tools.core`, MCP and discovered tools shut out), already tested through the
  production `create_agent` path (`gemini_cli_contract_allowlist_is_enforced_or_refused`,
  `a_gemini_cli_researcher_gets_only_its_roles_tools`, `a_gemini_cli_run_reaches_the_web_only_as_a_researcher`,
  `a_gemini_cli_argument_that_widens_a_restricted_run_is_refused`); no new test.
- Cursor CLI: outside, `--force` approves every command (gap-e44df9). New:
  `a_cursor_cli_run_starts_in_its_attempts_checkout` pins the launch line and the working directory.
- Hermes: outside. New: `a_hermes_cli_run_starts_with_roko_s_flags_alone` pins the adapter's argv
  (`--ignore-user-config`, no `--toolsets`/`--yolo`); ACP permission requests are rejected
  (`acp_permission_request_is_answered_by_hermes`).
- OpenClaw: `infer` is one model call with no tool (`build_argv_basic`); an ACP session approves the gateway's
  permission requests unless `require_confirmation` (`default_config`, `config_custom`); no new test.
- All four run in a Graph run only in per-task worktrees (decision 1214,
  `unguarded_cli_agents_never_run_in_the_shared_checkout`).

## Plan

Done as above.

## Done when

The three new tests pass and the table's module doc names every path; the `[[verify]]` command passes.

## Notes

- Untested still: the OpenClaw adapter's mapping `auto_approve_permissions = !provider.require_confirmation`
  (provider/openclaw.rs) through `create_agent`, which would need a mock ACP gateway.
- gap-831b17 (Gemini, Codex) and gap-e44df9 (Cursor) would put roko's guard in front of those agents' commands;
  each should then give its path a row in the table.

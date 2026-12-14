+++
id = "bug-dde014"
kind = "bug"
title = "Hermes one-shot passed the whole prompt on argv, and run_one_shot wrote stdin outside its timeout and swallowed every write error"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "S"
subsystem = ["roko-agent/harness"]
created = 2026-12-11
updated = 2026-12-11
last_verified = 2026-12-11
last_verified_rev = "a5b26aec2"
source = "audit agent-providers PROV-10 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RG1 (providers2)"
anchors = ["crates/roko-agent/src/harness/child_process_runner.rs::ChildProcessRunner", "crates/roko-agent/src/hermes/oneshot_agent.rs::HermesOneShotAgent"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = ["find-9e9448"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -n 'let _ = stdin' crates/roko-agent/src/harness/child_process_runner.rs && grep -rqw 'fn the_timeout_covers_writing_the_input' crates/roko-agent/src && cargo test -p roko-agent --lib -- the_timeout_covers_writing_the_input a_child_that_exits_without_reading_its_input_ends_the_run_with_its_exit the_chat_prompt_goes_on_stdin_and_never_on_the_command_line"

[closed]
at = 2026-12-11
at_ts = "2026-12-11T01:52:24Z"
commit = "a5b26aec2"
by = "RG1 providers2"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "run_one_shot writes stdin with process::write_prompt beside the output pumps inside the timeout, forgiving only a broken pipe; its unread cancel parameter, spawn_persistent and SpawnedChild are deleted. Hermes chat runs hermes chat --query-file - with the prompt on stdin (Hermes source in tmp/nous-research/cloned-repos/hermes-agent: hermes_cli/main.py _read_query_file reads stdin for -). hermes -z and openclaw infer stay on argv, documented: nothing in the repo shows them reading stdin. Tests: the_timeout_covers_writing_the_input, a_child_that_exits_without_reading_its_input_ends_the_run_with_its_exit, a_nonexistent_binary_is_an_io_error, the_chat_prompt_goes_on_stdin_and_never_on_the_command_line, a_chat_run_writes_its_prompt_to_the_clis_stdin; rcargo test -p roko-agent lib passed."
+++

## Problem

The Hermes one-shot agent passed the whole prompt on the command line (`hermes chat -q <prompt>`), and
`ChildProcessRunner::run_one_shot` wrote stdin, when given, before its timeout started and swallowed every write
error (`let _ = stdin.write_all(..)`), the opposite of bug-7d13f0's `process::write_prompt`. Its `_cancel`
parameter was never read.

## Why it matters

- A prompt on argv is readable by any local user through `ps` while the run lasts; prompts carry code, diffs and
  sometimes secrets.
- Linux caps one argument at 128 KiB (MAX_ARG_STRLEN): a large prompt fails to spawn with E2BIG.
- An unread stdin pipe blocked the run outside its timeout; a child that wrote output before reading input could
  deadlock against a full pipe.

## Where

- `crates/roko-agent/src/harness/child_process_runner.rs::ChildProcessRunner` (`run_one_shot`)
- `crates/roko-agent/src/hermes/oneshot_agent.rs::HermesOneShotAgent` (`build_argv`, `stdin_prompt`)
- `crates/roko-agent/src/openclaw/infer_agent.rs::OpenClawInferAgent` (left on argv, documented)

## Current state

Fixed on work/refactor-providers2 (2026-12-11, RG1): `run_one_shot` writes stdin with `write_prompt` beside the
output pumps, inside the timeout, and fails the run on a write error other than a broken pipe; the cancel
parameter is gone. Hermes `chat` reads its prompt from stdin with `--query-file -` (Hermes's own
`hermes_cli/main.py::_read_query_file` and `tests/hermes_cli/test_chat_query_file.py` in the clone at
tmp/nous-research/cloned-repos/hermes-agent show `-` reads stdin). `hermes -z` and `openclaw infer --prompt` keep
the prompt on argv: nothing in the repo shows either reading stdin.

## Plan

Done for Hermes chat. For `-z` and OpenClaw, switch once their stdin input is confirmed.

## Done when

The verify passes: a child that exits without reading 4 MiB of input ends the run with its exit, the timeout covers
the write, and no stdin write error is swallowed.

## Notes

Source: tmp/refactor-2026-12-09/audit/agent-providers.md, PROV-10. Hermes versions without `--query-file` would
refuse the flag; roko's default Hermes args already need a recent Hermes (`--ignore-user-config`).

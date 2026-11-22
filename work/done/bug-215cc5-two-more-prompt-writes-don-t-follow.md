+++
id = "bug-215cc5"
kind = "bug"
title = "Two more prompt writes don't follow bug-7d13f0's rule: agent_stream logs an agent that exits before reading its prompt as an error, and the SWE bench's agent command fails with 'Broken pipe' instead of its own exit and stderr"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-cli/runner"]
created = 2026-11-22
updated = 2026-11-22
last_verified = 2026-11-22
last_verified_rev = "1d2146874"
source = "roko-recovery's stdin audit after bug-7d13f0, at the round v8 lead's request (2026-11-22)"
discovered_from = "agent:roko-recovery (round v8, 2026-11-22)"
anchors = ["crates/roko-cli/src/runner/agent_stream.rs", "crates/roko-cli/src/bench.rs::run_agent_command", "crates/roko-agent/src/process/stdin.rs"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = ["bug-7d13f0", "bug-7a89a9"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn write_prompt_blocking' crates/roko-agent/src/process/stdin.rs && cargo test -p roko-cli --lib -- bench::tests::an_agent_command_that_exits_before_reading"

[closed]
at = 2026-11-22
at_ts = "2026-11-22T16:14:40Z"
commit = "1d2146874"
forced = false
evidence = "1d2146874 on work/bug-7a89a9. The stdin audit after bug-7d13f0 found two more prompt writes: runner/agent_stream.rs (carried on after a failed write but logged a broken pipe as an error) now writes through roko_agent::process::write_prompt, which closes stdin too; bench.rs run_agent_command (failed the SWE item with \"Broken pipe (os error 32)\" and lost the command exit and stderr) now writes through write_prompt_blocking, the same rule for std::process. MCP and ACP clients (persistent JSON-RPC, where a broken pipe means the server died) and the harness runner (already ignores write errors) are unchanged. Red first with a 4 MiB task to commands that never read it: run_agent_command returned \"Broken pipe (os error 32)\" for a command that exits 2 with \"no repository here\" and for one that prints its patch; now the first fails as \"agent command failed: no repository here\" and the second returns its patch; write_prompt_blocking has its own test. roko-cli bench and agent_stream tests 30 passed; roko-agent process::stdin tests pass; workspace clippy clean."
+++

## Problem

bug-7d13f0 gave roko one rule for writing a prompt to an agent's stdin, `roko_agent::process::write_prompt`. A broken
pipe means the agent stopped reading. That is no failure in itself, and the agent's exit status and output decide the
run. ExecAgent, ClaudeCliAgent and roko chat use it. Two more spawns write a prompt their own way:

- `crates/roko-cli/src/runner/agent_stream.rs`: an agent's startup writes its invocation to stdin. A failed write is
  already not fatal, but a broken pipe is logged as an error, "writing prompt to agent stdin", for what is an agent
  exiting before it reads.
- `crates/roko-cli/src/bench.rs::run_agent_command`: the SWE bench's agent command gets its task as JSON on stdin. If
  it exits before reading it all, the item fails with "Broken pipe (os error 32)", and the command's own exit and
  stderr are lost.

Found on 2026-11-19 by the stdin audit the round v8 lead asked for after bug-7d13f0. The MCP and ACP clients are
persistent JSON-RPC, where a broken pipe means the server died, so an error is right. The harness runner ignores write
errors already. chat_inline's pbcopy is no prompt.

## Why it matters

Goal core. The same agent behaviour should end the same way on every path, judged by what the agent did. A bench item
should report its command's own failure.

## Where

- `crates/roko-cli/src/runner/agent_stream.rs`.
- `crates/roko-cli/src/bench.rs::run_agent_command`.
- `crates/roko-agent/src/process/stdin.rs`: `write_prompt_blocking`, the rule for a blocking child.

## Plan

1. agent_stream uses `write_prompt`.
2. bench uses `write_prompt_blocking`, the same rule for `std::process`.
3. Red first, deterministically, with a 4 MiB prompt to commands that never read it. Today bench's runner fails with a
   broken pipe for a command that exits 2 with a message, and for one that prints its patch and exits 0.

## Done when

A broken pipe on either path counts as written, and the `[[verify]]` passes.

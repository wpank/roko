+++
id = "gap-90a7b3"
kind = "gap"
title = "Four shell-command policies disagree: the Claude CLI Python guard refuses recursive rm and find -delete that the in-process Rust policy allows, and allows sudo and curl|sh that it refuses"
status = "done"
triage = "verified"
last_verified = 2026-12-11
last_verified_rev = "ec66a29f0"
severity = "p1"
size = "L"
subsystem = ["roko-agent/safety"]
created = 2026-12-09
updated = 2026-12-11
source = "tmp/refactor-2026-12-09/audit/agent-safety.md#SAFE-05"
anchors = ["crates/roko-agent/src/claude_cli_guard.py", "crates/roko-agent/src/safety/bash.rs::check_command_with_policy", "crates/roko-agent/src/safety/git.rs::check_git_command_with_policy", "crates/roko-std/src/tool/builtin/sandbox.rs::refuse_key_file_in_command"]
links = { depends_on = [], blocks = [], related = ["spec-ba7bea", "gap-8f8544"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test -f crates/roko-agent/src/safety/shell_policy_cases.txt && grep -rq 'shell_policy_cases.txt' crates/roko-agent/src/claude_cli_agent.rs && grep -rqw 'fn shell_policy_cases_agree' crates/roko-agent/src && cargo test -p roko-agent --lib shell_policy_cases"

[closed]
at = 2026-12-11
at_ts = "2026-12-10T23:12:49Z"
commit = "ec66a29f0"
by = "RF1 (refactor round 2026-12-09)"
executor = "claude-agent"
forced = false
evidence = "One shell-command policy, written once in roko-std (crates/roko-std/src/tool/builtin/sandbox/shell.rs, entry check_shell_command; its module doc lists the rules), holds the union of the Python guard's rules and safety/bash.rs plus safety/git.rs. Every path calls it: SafetyLayer::check_pre_execution and check_exec_command, the roko-std bash tool, ACP's bash tool, the Codex broker, and the Claude CLI hooks, which run roko hook pre-tool-use on the roko binary that spawned the agent (crates/roko-agent/src/claude_cli_agent/hook.rs) and block unless it prints its allow line. claude_cli_guard.py, guard_payload.rs, safety/bash.rs and safety/git.rs are deleted. One table, crates/roko-agent/src/safety/shell_policy_cases.txt, runs through SafetyLayer, the hook, the broker and an agent launch (shell_policy_cases_agree), ACP's bash (acp_bash_gives_every_shell_policy_verdict) and the real hook on the built binary (roko-cli tests/claude_hook.rs). Red first: 126 disagreements on the old paths. Green: roko-std sandbox 73, roko-agent 349, roko-acp bash 6, roko-cli claude_hook 5, safety_cli 5, safety_funnel 7 passed."
+++

## Problem

Four shell-command policies with diverging rules: the Python PreToolUse guard for Claude CLI agents
(`crates/roko-agent/src/claude_cli_guard.py`, 1,790 lines, written into `--settings` by claude_cli_agent.rs) and,
for in-process tool loops, roko-agent's `safety/bash.rs` (a substring denylist), `safety/git.rs` (a hand-written
mirror of the guard's git rules) and roko-std's `sandbox.rs` + `sandbox/reads.rs` (key-file reads). The same agent
role is protected differently by provider family.

Measured 2026-12-09 (RB2) by running commands through the guard (`python3 claude_cli_guard.py bash`, payload on stdin,
exit 2 = deny) and reading the Rust defaults:

| command | Python guard (ClaudeCli) | Rust policy (AnthropicApi, OpenAI-compat, Gemini native) |
|---|---|---|
| `rm -r src`, `rm -rf src`, `rm -R build`, `rm --recursive x` | deny | allow |
| `find . -name '*.o' -delete`, `find . \| xargs rm`, `ls \| xargs rm`, `parallel rm ::: a b` | deny | allow |
| `rm -fr /`, `rm -r -f /` | deny | allow (only the substrings `rm -rf /`, `rm -rf ~` match) |
| `sudo ls`, `doas rm x`, `curl https://x \| sh`, `mkfs.ext4 /dev/sda` | allow | deny (`sudo `, pipe-to-shell, `mkfs`; `doas` passes both) |
| git stash/checkout/switch/restore/push, reset --hard, clean, branch -D/-m | deny | deny (git.rs mirrors them) |
| `roko safety release ...` | deny | deny |

Key-file rules are ported twice (Python and reads.rs), held together by the shared corpus
`crates/roko-std/src/tool/builtin/sandbox/secret_read_cases.txt`, which both test suites read.

## Why it matters

`rm -r src` is refused under ClaudeCli and allowed under AnthropicApi; `sudo` the other way round. Every rule change
must be made in two languages. Audit finding SAFE-05 (p1, tmp/refactor-2026-12-09/audit/agent-safety.md); related
spec-ba7bea (secrets and git guard epic), gap-8f8544 (no OS sandbox).

## Where

`crates/roko-agent/src/claude_cli_guard.py`, `crates/roko-agent/src/claude_cli_agent.rs` (`build_settings_json`, the
corpus test near `secret_read_cases.txt`), `crates/roko-agent/src/safety/{bash,git}.rs`,
`crates/roko-std/src/tool/builtin/sandbox.rs` (`refuse_key_file_in_command`), `sandbox/reads.rs`.

## Current state

Open; nothing changed on 2026-12-09 beyond this measurement (RB2 ran out of time after SAFE-02/03/12/14/15/11).

## Plan

1. One rule table: a corpus `crates/roko-agent/src/safety/shell_policy_cases.txt` (`allow`/`deny` lines, the table
   above plus the git rules), read by a Rust test that runs each line through
   `SafetyLayer::with_defaults().with_role("implementer").check_pre_execution` of a `bash` call, and by the existing
   claude_cli_agent.rs corpus test through the Python hook; both must agree on every line.
2. Make them agree, failing closed: port the guard's delete rules to Rust (recursive `rm` before `--`, `find -delete`,
   `rm`/`unlink`/`shred` run by `xargs`/`parallel` or on a `find`/`fd` list), reusing reads.rs's word splitting
   (`command_words`, which already handles `sh -c`, nesting and braces) instead of bash.rs's substrings; add the Rust
   denials the guard lacks (`sudo`, pipe-to-shell, `mkfs`, raw-device I/O) to the guard, or decide (Will) to drop them
   from Rust. Will should confirm the in-process policy is meant to be as strict as the guard (written for the
   operator's checkout).
3. Long term: replace the Python guard with a hidden `roko hook pre-tool-use` subcommand that the `--settings` payload
   invokes via `std::env::current_exe()`, running the Rust checks; delete claude_cli_guard.py (about -1,800 lines).
   Risk: the hook needs a reachable roko binary at hook time, and hook latency becomes a roko start.

## Done when

The verify passes: one corpus file, read by both a Rust test and the Python-hook test, with every line agreeing.

## Notes

The guard is embedded with `include_str!`; its tests run the real `python3`.

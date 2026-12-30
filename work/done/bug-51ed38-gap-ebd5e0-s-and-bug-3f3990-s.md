+++
id = "bug-51ed38"
kind = "bug"
title = "gap-ebd5e0's and bug-3f3990's verify commands can pass before their Done when holds"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["tools/work"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "d2928f4ca"
source = "tmp/refactor-2026-12-09/r4/audit/test-quality.md#TQ-11"
discovered_from = "round 4 test-quality audit (2026-12-30), finding TQ-11"
anchors = ["work/items/gap-ebd5e0-roko-s-own-agent-tools-bash-run.md", "work/items/bug-3f3990-the-linux-firejail-plugin-sandbox-ignores.md"]
lane = "tracker"
links = { depends_on = [], blocks = [], related = ["gap-ebd5e0", "bug-3f3990", "bug-c1649d", "bug-19ced9"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'fn bash_tool_command_gets_no_github_login' work/*/gap-ebd5e0-*.md && grep -q 'fn an_approved_staged_call_gets_no_github_login' work/*/gap-ebd5e0-*.md && grep -q 'fn a_shell_exec_cell_command_gets_no_github_login' work/*/gap-ebd5e0-*.md && grep -q -- '--read-only=' work/*/bug-3f3990-*.md"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T17:53:45Z"
commit = "d2928f4ca"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "d2928f4ca: gap-ebd5e0 has four verifies, one per part of its Done when: the apply_tool_env helper test guarded by its own name, and for roko-std bash and run_tests, an approved staged call (effects_apply.rs) and a ShellExec cell, a grep that the call site uses apply_tool_env plus a test named for that path. bug-3f3990s verify also greps extension_loader.rs for a --read-only= firejail rule, and its note says the named test must build on every OS, since work.py verify now fails a step that runs no test (bug-19ced9). work.py verify --static-only: all five fail on todays code, as open items should; check --lint lists none of them. bug-c1649d, the findings third case, is held (dec-e70592) and was left. The verify passes."
+++

## Problem

Two open items' `[[verify]]` commands can pass before the item's Done when holds:

- gap-ebd5e0 guards its cargo step with a grep for the production fn (`fn apply_tool_env`), not for the test it runs
  (`apply_tool_env_strips_github_env`). It passes as soon as that fn exists, with no test of it, and checks none of
  the four call sites (roko-std's `bash` and `run_tests`, an approved staged call, a `ShellExec` cell) that its Done
  when names.
- bug-3f3990's test subject, the firejail argument list, is built inside the launcher's `#[cfg(target_os = "linux")]`
  arm. A test of it written there builds only on Linux, so on macOS, where verify runs, the filter matches no test and
  the verify passes.

A third, bug-c1649d (its verify greps for the problem pattern, and its filter names a test that does not exist yet),
is on hold (`hold = ...`, dec-e70592), so it is Will's and is left as it is.

## Why it matters

Goal `tooling`: a verify that passes on a partial fix lets an item close without doing what its Done when says. Found
by the round 4 test-quality audit, finding TQ-11 (`tmp/refactor-2026-12-09/r4/audit/test-quality.md`).

## Where

The two items' `[[verify]]` tables: `work/items/gap-ebd5e0-roko-s-own-agent-tools-bash-run.md` and
`work/items/bug-3f3990-the-linux-firejail-plugin-sandbox-ignores.md`.

## Current state

At c95f4bfc7 both verifies are as described. bug-19ced9 makes `work.py verify` fail a cargo test step that runs no
test, which settles bug-3f3990's macOS case at run time, but not gap-ebd5e0's.

## Plan

- gap-ebd5e0: one verify per part of Done when. The helper's own test (guarded by its own name), and for each of the
  four call sites, a grep that it uses `apply_tool_env` and a test named for that path.
- bug-3f3990: check that the launcher passes firejail a `--read-only=` rule, which both cases of the item's Plan need,
  and keep its named test, which must now build on every OS.

## Done when

Both items' verifies fail on today's code and name what each part of their Done when needs, and the `[[verify]]`
command passes.

## Notes

Item edits change only the `[[verify]]` tables and add a dated note to each body.

+++
id = "bug-b9c232"
kind = "bug"
title = "A symlink in the worktree takes a file tool's write or read out of it: write_file's fixed roko-tmp staging name, dangling links, three resolvers"
status = "done"
triage = "verified"
last_verified = 2026-12-09
last_verified_rev = "fc9192317"
severity = "p1"
size = "M"
subsystem = ["roko-agent/safety"]
created = 2026-12-09
updated = 2026-12-30
source = "tmp/refactor-2026-12-09/audit/agent-safety.md#SAFE-02"
anchors = ["crates/roko-std/src/tool/builtin/sandbox.rs::resolve_path", "crates/roko-std/src/tool/builtin/write_file.rs::Handler", "crates/roko-agent/src/safety/path.rs::canonicalize_with_policy", "crates/roko-acp/src/builtin_tools.rs::resolve_path"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -q 'roko-tmp\")' crates/roko-std/src/tool/builtin/write_file.rs && grep -qw 'fn write_file_staging_ignores_a_planted_link' crates/roko-std/tests/builtin_handlers.rs && grep -qw 'fn a_dangling_symlink_out_of_the_worktree_is_an_escape' crates/roko-agent/src/safety/path.rs && cargo test -p roko-std --test builtin_handlers -- write_file_staging_ignores_a_planted_link file_tools_refuse_a_symlink_out_of_the_worktree && cargo test -p roko-agent --lib -- safety::path::tests::a_dangling_symlink_out_of_the_worktree_is_an_escape && cargo test -p roko-acp --lib -- acp_file_tools_refuse_a_symlink_out_of_the_workdir"
superseded = "2026-12-30: 5169bccfb gave ACP sessions roko-std's file tools and deleted acp_file_tools_refuse_a_symlink_out_of_the_workdir, so the last step ran no test; verify 2 keeps the roko-std and roko-agent steps, which cover the ACP path now"
superseded_by = "5169bccfb"

[[verify]]
command = "! grep -q 'roko-tmp\")' crates/roko-std/src/tool/builtin/write_file.rs && grep -qw 'fn write_file_staging_ignores_a_planted_link' crates/roko-std/tests/builtin_handlers.rs && grep -qw 'fn a_dangling_symlink_out_of_the_worktree_is_an_escape' crates/roko-agent/src/safety/path.rs && cargo test -p roko-std --test builtin_handlers -- write_file_staging_ignores_a_planted_link file_tools_refuse_a_symlink_out_of_the_worktree && cargo test -p roko-agent --lib -- safety::path::tests::a_dangling_symlink_out_of_the_worktree_is_an_escape"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T18:46:28Z"
commit = "fc9192317"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "fc9192317: roko_std sandbox::resolve_path resolves every symlink, dangling ones included, and is the one resolver of roko-std file tools, SafetyLayer (safety/path.rs) and roko-acp builtin tools; write_file stages through roko_fs atomic_write_bytes (unique O_EXCL sibling). Red-first tests pass: roko-std write_file_staging_ignores_a_planted_link and file_tools_refuse_a_symlink_out_of_the_worktree, roko-agent a_dangling_symlink_out_of_the_worktree_is_an_escape, roko-acp acp_file_tools_refuse_a_symlink_out_of_the_workdir"
+++

## Problem

A symlink in the worktree could take a file tool's write or read out of it.

- `write_file` staged its content in a fixed sibling, `<stem>.roko-tmp` (`absolute.with_extension("roko-tmp")`),
  written with `tokio::fs::write`, which follows symlinks, and then renamed over the target. A link planted at that
  name (by `bash ln -s`, which no policy refuses, or shipped in the repository being worked on) made
  `write_file src/main.rs` write the agent's content to wherever the link pointed (`~/.bashrc`, `.roko/.env`), and
  the rename then left `src/main.rs` a symlink to it. `a.rs` and `a.toml` also shared one staging name.
- A dangling symlink passed both path checks: roko-agent's `canonicalize_with_policy` fell back to the parent when
  `canonicalize()` failed and re-attached the link's own name (inside the worktree) instead of its target; roko-std's
  `require_within_worktree` was purely lexical, so with no `SafetyLayer` in front (roko-std's own resolver, tests) a
  live symlink out of the worktree passed too (`read_file out/secret.txt` read outside).
- Three resolvers with different rules: roko-std's lexical one, roko-agent's canonicalizing one, and roko-acp's
  builtin tools' own (`resolve_path_for_write` checked only the parent, so a write through a link escaped).

## Why it matters

Worktree confinement of the file tools is the only path confinement in-process tool loops have (bash has none at the
policy layer, there is no OS sandbox: gap-8f8544). Repository content alone could redirect a write, no prompt
injection needed. Audit findings SAFE-02 and SAFE-03 (tmp/refactor-2026-12-09/audit/agent-safety.md); SAFE-01's dead
`deny_symlinks` knob goes with the old resolver.

## Where

- `crates/roko-std/src/tool/builtin/sandbox.rs`: `resolve_path`, `ResolvedPath`, `physical_path`,
  `require_within_worktree`, `refuse_key_file`.
- `crates/roko-std/src/tool/builtin/write_file.rs`: the staging write.
- `crates/roko-agent/src/safety/path.rs`: `canonicalize_with_policy`, `is_within_worktree`, `resolve_file`.
- `crates/roko-acp/src/builtin_tools.rs`: `resolve_path`, `exec_write_file`.

## Current state

Fixed on branch work/refactor-safety: one resolver (`roko_std::tool::builtin::sandbox::resolve_path`) walks a path
component by component and resolves every symlink, dangling ones included, the way the OS does on open; key files and
the audit vault are refused in the lexical and the resolved form; the escape check compares resolved forms; the tools
open the resolved path. `write_file` stages through `roko_fs::atomic::atomic_write_bytes` (unique O_EXCL sibling,
fsync, rename). roko-agent's `canonicalize_with_policy` and roko-acp's file tools call the same resolver;
`canonicalize_under`, `deny_symlinks` and the lexical/fallback resolvers are deleted.

## Plan

Done as above. Left open (documented in sandbox.rs): a link swapped in between check and open by a concurrent writer
(no `openat2(RESOLVE_BENEATH)`); grep/glob directory walks still follow symlinked directories (filed separately).

## Done when

The new tests pass: roko-std `write_file_staging_ignores_a_planted_link`,
`file_tools_refuse_a_symlink_out_of_the_worktree`, roko-agent
`safety::path::tests::a_dangling_symlink_out_of_the_worktree_is_an_escape`, roko-acp
`acp_file_tools_refuse_a_symlink_out_of_the_workdir`; `write_file.rs` no longer names a `roko-tmp` staging file.

## Notes

Behaviour change: a symlink inside the worktree to a file inside it is now written through (its target changes, the
link stays), as `edit_file` already did; before, `write_file` replaced the link with a regular file. Live symlinks out
of the worktree were already refused by `SafetyLayer`; roko-std's handlers now refuse them on their own too.

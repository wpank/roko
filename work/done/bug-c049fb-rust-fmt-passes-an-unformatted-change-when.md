+++
id = "bug-c049fb"
kind = "bug"
title = "rust:fmt passes an unformatted change when the working directory's path isn't canonical: rustfmt names files by their canonical path (/private/var/... for /var/...), which fmt_diff_paths can't make relative to the directory as given, so no changed file reads unformatted"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-cli/graph_task_dispatch"]
created = 2026-11-19
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "8b2988e12"
source = "round v8 roko-recovery, while fixing bug-eab239 (2026-11-19)"
discovered_from = "agent:roko-recovery (round v8, 2026-11-19)"
anchors = ["crates/roko-cli/src/graph_task_dispatch/rust_checks.rs::fmt_diff_paths", "crates/roko-cli/src/graph_task_dispatch/sibling_settle.rs::workspace_path", "crates/roko-cli/src/graph_task_dispatch/sibling_settle.rs::relative_to"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = ["bug-eab239"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn rust_fmt_refuses_an_unformatted_change_through_a_symlink' crates/roko-cli/src/graph_task_dispatch/rust_checks.rs && grep -qw 'fn locates_a_canonical_path_through_a_symlink' crates/roko-cli/src/graph_task_dispatch/sibling_settle.rs && cargo test -p roko-cli --lib through_a_symlink"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T15:26:15Z"
commit = "8b2988e12"
by = "W3 (refactor round 2026-12-09)"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-09T14:24:27Z"
model = "claude-opus-5-5"
forced = false
evidence = "8b2988e12: fmt_diff_paths (rust_checks.rs) and workspace_path (sibling_settle.rs) read a tool's paths with sibling_settle::relative_to, moved from red_flags.rs: an absolute path relative to the tree, compared as given, then with the root canonical, then both canonical. Red first at e440a3d02 with tests that make their own symlink: fmt_reads_a_canonical_path_through_a_symlink, locates_a_canonical_path_through_a_symlink and rust_fmt_refuses_an_unformatted_change_through_a_symlink (a real cargo fmt --check in a working tree under the link passed the unformatted change) fail before and pass after, with relative_to_compares_canonical_paths_through_a_symlink. The verify passes (4 tests); cargo test -p roko-cli: 5,055 passed, 0 failed; clippy -D warnings and nightly fmt clean."
+++

## Problem

The task's Rust checks (find-fc5cdd) refuse an attempt that leaves a file it changed unformatted. `fmt_judged` reads
the files `cargo fmt --check` shows a diff of from its `Diff in <path>:<line>:` headers, makes each relative to the
attempt's working directory (`fmt_diff_paths`), and fails the check when one is a file the attempt changed.

rustfmt names each file by its canonical path. When the working directory is reached through a symlink, the header's
path doesn't start with it. On macOS that's `/var/folders/...`, which is `/private/var/folders/...`, and the same holds
for any workspace under a symlinked directory. The prefix doesn't strip, the path stays absolute, no changed file
matches, and the check passes the unformatted change.

Seen on 2026-11-19 (round v8, while fixing bug-eab239):
- With `TMPDIR=/var/folders/.../T/rr8-tmp`, `rust_task_checks_refuse_an_unformatted_change` fails at
  `rust_checks.rs:521`: "rust:fmt refuses the unformatted change", but the attempt passed.
- With the scratchpad's `/private/tmp/...` it passes.
- `cargo fmt --check` in a crate under `/var/folders/...` prints `Diff in /private/var/folders/.../src/lib.rs:1:`.

## Why it matters

Goal core. A check that passes an unformatted change lets a later task, or CI, pay for it. That is what find-fc5cdd
set out to stop.

## Where

- `crates/roko-cli/src/graph_task_dispatch/rust_checks.rs::fmt_diff_paths`.
- The same assumption, in the sibling parser of the task's checks:
  `crates/roko-cli/src/graph_task_dispatch/sibling_settle.rs::workspace_path`, which makes the error locations a
  failed verify step prints (rustc's `-->`, tsc, eslint, vitest, panics) relative to the working tree, to tell
  whether a sibling task's `files` hold them. A canonical absolute path stayed absolute, so a sibling or the task
  that declares a directory (`src/sibling/`) never held it, and a failure a sibling caused stayed the task's own.

## Current state

Checked 2026-12-09 at `e440a3d02` (refactor round, W3). Of the other places in the checks code that read paths
from a tool's output: `red_flags.rs::relative_to` already compared canonical paths as well, `plan_handback.rs`
matches a file as the end of a longer path (so a canonical prefix does not matter), `commands/diagnose.rs` keeps
the path as printed, and `baseline_verify.rs` and `pack_rungs.rs` walk the tree from the root they are given.
`sibling_settle/verify_scope.rs::place` compares an authored command's absolute paths with the working tree as
given; that reads command text, not tool output, and is left as it is.

## Plan

1. One helper, `sibling_settle.rs::relative_to` (moved from `red_flags.rs`, beside `declares`): an absolute path
   relative to the tree, compared as given, then with the root canonical, then both canonical. `fmt_diff_paths`,
   `workspace_path` and the red-flag screen use it.
2. Tests that create their own `real/` and a `link` to it, so they fail on any machine: `fmt_diff_paths` and
   `workspace_path`/`blocking_siblings` given the canonical path, `relative_to` from both sides, and a dispatch whose
   working tree is reached through the link, where a real `cargo fmt --check` prints canonical paths.

## Done when

An unformatted change fails `rust:fmt` in a working directory reached through a symlink, and the `[[verify]]`
passes.

## Notes

- `relative_to` returns `None` for a relative path rather than canonicalizing it: a relative path is relative to
  the directory the tool ran in, not to roko's own working directory.

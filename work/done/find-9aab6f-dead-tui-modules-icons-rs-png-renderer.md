+++
id = "find-9aab6f"
kind = "finding"
title = "Dead TUI modules: icons.rs, png_renderer.rs with the tui-png feature, smoothing.rs and the source-dir index watcher had no caller"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-cli/tui"]
created = 2026-12-09
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "c611bc655"
source = "audit cli-tui TUI-12 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RD3 (tui)"
anchors = ["crates/roko-cli/src/tui/mod.rs", "crates/roko-cli/src/tui/fs_watch.rs", "crates/roko-cli/Cargo.toml"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e crates/roko-cli/src/tui/icons.rs && test ! -e crates/roko-cli/src/tui/png_renderer.rs && test ! -e crates/roko-cli/src/tui/smoothing.rs && ! grep -rqE 'tui-png|watch_source_dirs_with_index_rebuild|task_progress_smooth' crates/roko-cli && cargo check -p roko-cli --tests"

[closed]
at = 2026-12-10
at_ts = "2026-12-09T23:39:54Z"
commit = "c611bc655"
forced = false
evidence = "c611bc655 on work/refactor-tui deletes tui/icons.rs, tui/png_renderer.rs with the tui-png feature, tui/smoothing.rs with TuiState.task_progress_smooth, and fs_watch.rs watch_source_dirs_with_index_rebuild and rebuild_index_from_workdir (about 950 lines, none with a caller); screenshot_diff.rs docs no longer name the feature and docs/v3/25-TUI.md no longer lists smoothing.rs. cargo check -p roko-cli --tests passes."
+++

## Problem

Several TUI modules and items had no caller and looked live: `tui/icons.rs` (105 lines, no `icons::` user),
`tui/png_renderer.rs` (513 lines behind the `tui-png` feature; Cargo.toml itself said "no callers outside the module
itself"), `tui/smoothing.rs` (110 lines; its only use, `TuiState.task_progress_smooth`, was set in `TuiState::new` and
never read) and fs_watch.rs's `watch_source_dirs_with_index_rebuild` with `rebuild_index_from_workdir` (about 200
lines, no caller). `App::new` was a line-for-line copy of `new_with_page(root, None)`.

## Why it matters

About 950 lines that a reader has to rule out, and a cargo feature nobody builds. Audit finding TUI-12
(tmp/refactor-2026-12-09/audit/cli-tui.md).

## Where

`crates/roko-cli/src/tui/mod.rs` (module list), `crates/roko-cli/src/tui/fs_watch.rs`, `crates/roko-cli/src/tui/state/mod.rs`,
`crates/roko-cli/Cargo.toml` (`[features]`), `docs/v3/25-TUI.md` (the post-processing list named smoothing.rs).

## Current state

Done: the three files, the `tui-png` feature, the `task_progress_smooth` field and the source-dir watcher are deleted;
`App::new` calls `new_with_page(root, None)` (since bug-89117a's commit). `tui-png` was not in decision 9201's parked
list, and no CI workflow builds it; gap-4f1f10 (TUI PNG snapshot rendering) stays parked as "not planned unless
revived", and would start over.

## Plan

Done as above.

## Done when

The files and items are gone and roko-cli builds; the verify passes.

## Notes

None.

+++
id = "bug-1cc02c"
kind = "bug"
title = "TUI panicked on a non-ASCII model, provider, path or task name: str slicing at byte offsets in the cost-by-model widget and ten other places"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "S"
subsystem = ["roko-cli/tui"]
created = 2026-12-09
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "ffc64c1ad"
source = "audit xcut XCUT-08 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RD3 (tui)"
anchors = ["crates/roko-cli/src/tui/widgets/cost_by_model.rs::truncate_model", "crates/roko-cli/src/tui/display_utils.rs::head_chars", "crates/roko-cli/src/tui/segment.rs::split_on_sentences"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn truncate_model_handles_multibyte' crates/roko-cli/src/tui && grep -rqw 'fn long_lines_split_between_characters' crates/roko-cli/src/tui && ! grep -q 's\\[\\.\\.max_len\\]' crates/roko-cli/src/tui/widgets/cost_by_model.rs && cargo test -p roko-cli --lib -- multibyte between_characters"

[closed]
at = 2026-12-10
at_ts = "2026-12-09T23:33:59Z"
commit = "ffc64c1ad"
forced = false
evidence = "ffc64c1ad on work/refactor-tui. display_utils::head_chars and tail_chars are the character-safe cuts; truncate_model (cost_by_model.rs), split_on_sentences (segment.rs), shorten_model_name (parallel_pool.rs), shorten_path (git_view.rs), plan_detail.rs, task_picker.rs, dashboard_model.rs, logs_view.rs and learning_view.rs use them and count characters, and the private truncate_str copies give way to display_utils::truncate. Red first: truncate_model_handles_multibyte, long_lines_split_between_characters, shorten_path_keeps_multibyte_characters_whole and shorten_model_name_keeps_multibyte_characters_whole panicked with byte index N is not a char boundary; they pass now with head_and_tail_chars_cut_between_characters and the 701 tests of cargo test -p roko-cli --lib tui::; clippy -p roko-cli clean."
+++

## Problem

The cost-by-model widget's `truncate_model` cut model and provider names at byte offsets (`s[..max_len]`,
`&s[..half]`, `&s[end_start..]`) with no character-boundary check. Provider names come from `roko.toml` and model
ids from providers, so a name like `Modèle-très-long-nom-de-fournisseur` panicked the TUI thread
(`end byte index 11 is not a char boundary; it is inside 'è'`). A sweep of the TUI found the same pattern on other
user or model text:

- `segment.rs::split_on_sentences`: agent output lines over 120 bytes (`line[..120]`, `split_at(120)`)
- `widgets/parallel_pool.rs::shorten_model_name`: model names (`s[..12]`)
- `views/git_view.rs::shorten_path`: worktree paths, cut from the end
- `modals/plan_detail.rs`: task labels (`[..20]`) and gate output (`[..38]`; roko's own steps print `✗`)
- `modals/task_picker.rs`: task titles
- `dashboard_model.rs`: knowledge entry previews (`[..117]`)
- `views/logs_view.rs`: error context lines (`[..100]`, twice)
- `views/learning_view.rs`: model labels (`[..12]`, twice), playbook names and goals, and a private `truncate_str`
- `views/providers_view.rs`: a private `truncate_str`

All of them also measured text in bytes, so a short non-ASCII name was cut although it fit.

## Why it matters

A panic on user-controlled input in `roko dashboard` and `roko plan run --tui`. Audit finding XCUT-08
(tmp/refactor-2026-12-09/audit/xcut.md).

## Where

`crates/roko-cli/src/tui/display_utils.rs::head_chars` and `::tail_chars` are the character-safe cuts; the sites
above use them, and the two private `truncate_str` copies are replaced by `display_utils::truncate`.

## Current state

Fixed; each site keeps its output for ASCII text (same widths, same `..`/`...`/`…` markers) and counts characters.
Commit hashes and the hashed episode signature are still cut by bytes: they are ASCII hex.

## Plan

Done as above. The wider consolidation of the TUI's truncators and formatters is TUI-13/XCUT-09.

## Done when

`truncate_model_handles_multibyte`, `shorten_path_keeps_multibyte_characters_whole`,
`shorten_model_name_keeps_multibyte_characters_whole`, `long_lines_split_between_characters` and
`head_and_tail_chars_cut_between_characters` pass; the verify passes.

## Notes

None.

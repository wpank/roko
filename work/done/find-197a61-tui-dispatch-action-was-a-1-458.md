+++
id = "find-197a61"
kind = "finding"
title = "TUI dispatch_action was a 1,458-line match over every action; it now routes to one documented handler per concern"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "M"
subsystem = ["roko-cli/tui"]
created = 2026-12-09
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "27a599dd7"
source = "audit cli-tui TUI-14 part 1 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RD3 (tui)"
anchors = ["crates/roko-cli/src/tui/app/actions/mod.rs::App::dispatch_action"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = ["find-91587a"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test -f crates/roko-cli/src/tui/app/actions/navigation.rs && test -f crates/roko-cli/src/tui/app/actions/run_control.rs && ! test -e crates/roko-cli/src/tui/app/actions.rs && grep -q 'self.dispatch_navigation(action)' crates/roko-cli/src/tui/app/actions/mod.rs && cargo test -p roko-cli --lib tui::app"

[closed]
at = 2026-12-10
at_ts = "2026-12-10T00:20:28Z"
commit = "27a599dd7"
forced = false
evidence = "27a599dd7 on work/refactor-tui turns app/actions.rs into app/actions/: dispatch_action is a routing match naming every TuiAction variant, and the arms moved verbatim into ten documented handlers (navigation, scroll, modal, prompt, notification, approval, run_control, config_edit, text_input, view; 101 to 215 lines each). The 697 tests of cargo test -p roko-cli --lib tui:: pass unchanged and cargo check -p roko-cli --tests has no warnings. Part 2 (the snapshot appliers) is find-91587a."
+++

## Problem

`App::dispatch_action` (`crates/roko-cli/src/tui/app/actions.rs`) was one 1,458-line `match TuiAction` mixing
navigation, scrolling, modals, prompts, notifications, approvals, run control, the config editor, text input and view
toggles. Every TUI change went through it, so merge conflicts were certain and no reader could hold it.

## Why it matters

The most-edited function in the TUI. Audit finding TUI-14, part 1 (tmp/refactor-2026-12-09/audit/cli-tui.md).

## Where

`crates/roko-cli/src/tui/app/actions/mod.rs::App::dispatch_action` routes; one handler per concern beside it:
`navigation.rs`, `scroll.rs`, `modal.rs`, `prompt.rs`, `notification.rs`, `approval.rs`, `run_control.rs`,
`config_edit.rs`, `text_input.rs`, `view.rs`, each with a module doc saying what it owns.

## Current state

Done: the arms moved verbatim into the handlers (paths rewritten from `super::super::` to `crate::tui::`).
`dispatch_action` is a routing match that names every `TuiAction` variant, so a new action does not compile until it
has a handler; each handler ends with an `unreachable!` arm for what it is not routed. Behaviour is the same, with one
difference: the five arms that returned early from `dispatch_action` (a held task decided by approve/reject, an
approval resolved by `y`, a confirmed quit) now return from their handler, so `clamp_scroll_state_to_view` runs after
them too; it is idempotent and also runs on every draw.

## Plan

Done as above. Part 2, the snapshot appliers, is find-91587a.

## Done when

`dispatch_action` only routes and the handlers live in the concern files; the TUI tests pass unchanged; the verify
passes.

## Notes

None.

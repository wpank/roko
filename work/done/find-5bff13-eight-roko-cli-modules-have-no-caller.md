+++
id = "find-5bff13"
kind = "finding"
title = "Eight roko-cli modules have no caller: repl, clean, oneshot, episode, deployment, dry_run, hints and spinner"
status = "done"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-cli"]
created = 2026-12-11
updated = 2026-12-11
last_verified = 2026-12-11
last_verified_rev = "bb1ece836"
source = "tmp/refactor-2026-12-09/audit/cli-misc.md#MISC-01"
anchors = ["crates/roko-cli/src/lib.rs"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE 'ReplMode|EpisodePolicy|SigstoreVerifier|mod (repl|clean|episode|deployment|dry_run|hints|spinner);' crates/roko-cli/src && test ! -e crates/roko-cli/src/oneshot.rs && cargo build -p roko-cli"

[closed]
at = 2026-12-11
at_ts = "2026-12-11T02:08:30Z"
commit = "4d4a373f9"
executor = "claude-agent"
forced = false
evidence = "4d4a373f9: repl.rs, clean.rs, oneshot.rs, episode.rs, deployment.rs, dry_run.rs, hints.rs and spinner.rs (about 1,620 lines), their pub mod lines and the SigstoreVerifier, EpisodePolicy and ReplCommand/ReplMode/WorkspaceContext re-exports are deleted, with lib.rs changelog comments about earlier removals. rg over crates/ and apps/ for every module path, exported item and function found only the files. rcargo test -p roko-execution -p roko-cli --lib --bin roko passed (3678 + 457 + 52; the only failures were later commits red tests)."
+++

## Problem

Eight files under `crates/roko-cli/src/` had no caller: `repl.rs` (715 lines, a third slash-command set whose doc
described a REPL mode that `roko` no longer enters), `clean.rs` (340, ANSI and chain-of-thought sanitizers),
`oneshot.rs` (179, not even declared by a `mod`, although lib.rs said it "was removed in #363"), `episode.rs`
(158), `deployment.rs` (114), `dry_run.rs` (52), `hints.rs` (49) and `spinner.rs` (17), plus their `pub mod` lines and
the `pub use` re-exports `SigstoreVerifier`, `EpisodePolicy` and `ReplCommand`/`ReplMode`/`WorkspaceContext`.

## Why it matters

About 1,600 lines that compiled, carried tests and misled readers about how chat and runs work.

## Where

`crates/roko-cli/src/lib.rs` and the eight files.

## Current state

Re-checked on 2026-12-11 against main 1242a776c: `rg` over `crates/` and `apps/` (paths, names and every exported
item, including `crate::`/`roko_cli::` paths) finds nothing outside the files and their lib.rs lines. Think-tag
stripping that providers need lives in roko-agent (`translate/hermes.rs`), and `term_style::strip_ansi` is the CLI's
ANSI stripper, so nothing depended on `clean.rs`.

## Plan

Delete the files, their `pub mod` lines and re-exports, and lib.rs's changelog comments about removed modules.

## Done when

`rg -n 'ReplMode|EpisodePolicy|SigstoreVerifier|mod (repl|clean|episode|deployment|dry_run|hints|spinner)\b'
crates/roko-cli/src` is empty and roko-cli builds and tests pass.

## Notes

The `pub use` re-exports were public API of the `roko_cli` lib; no crate or app in the workspace imported them.

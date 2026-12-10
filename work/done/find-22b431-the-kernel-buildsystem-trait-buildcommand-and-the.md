+++
id = "find-22b431"
kind = "finding"
title = "The kernel BuildSystem trait, BuildCommand and the five language-crate impls were exercised only by their own tests; the gates run builds through roko-gate's own BuildSystem enum"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-lang-typescript"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "5da9dcb64"
source = "audit core CORE-14 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RD1 (core)"
anchors = ["crates/roko-lang-rust/src/lib.rs::RustLanguageProvider", "crates/roko-lang-go/src/lib.rs::GoLanguageProvider", "crates/roko-lang-typescript/src/lib.rs::TypeScriptLanguageProvider", "crates/roko-gate/src/payload.rs::BuildSystem"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e crates/roko-core/src/build.rs && ! grep -rq 'impl BuildSystem for' crates --include='*.rs' && cargo build -p roko-lang-rust -p roko-lang-go -p roko-lang-typescript -p roko-index"

[closed]
at = 2026-12-10
at_ts = "2026-12-09T23:45:18Z"
commit = "5da9dcb64"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "5da9dcb64 on work/refactor-core. Deleted roko_core::build (BuildSystem, BuildCommand) and the five language-crate impls with their tests; the lang crates keep their LanguageProvider impls; docs/v3/34-CODE-INTELLIGENCE.md updated. Branch checks: clippy --workspace -D warnings and clippy -p roko-serve --features groups pass; test --workspace --no-fail-fast passed 17104 tests with one failure, the new CORE-15 test, fixed in cb0de2660 (roko-core lib then 1990 of 1990)."
+++

## Problem

roko had two `BuildSystem`s. The kernel trait `roko_core::build::BuildSystem` (with `BuildCommand`), and its five
impls in the language crates (`CargoBuildSystem`, `GoBuildSystem`, `NpmBuildSystem`, `PnpmBuildSystem`,
`YarnBuildSystem`), were exercised only by their own unit tests; the gates detect and run the build through roko-gate's
own `payload::BuildSystem` enum. A reader looking for how roko knows to run `cargo test` or `npm test` found the
kernel trait first.

## Why it matters

Two catalogues of build commands that already differ in shape, and about 650 lines no path runs.

## Where

`crates/roko-core/src/build.rs`, `crates/roko-lang-rust/src/lib.rs`, `crates/roko-lang-go/src/lib.rs`,
`crates/roko-lang-typescript/src/lib.rs`; the live one is `crates/roko-gate/src/payload.rs`.

## Current state

The trait, `BuildCommand` and the five impls are deleted with their tests. The language crates keep their
`LanguageProvider` impls, which roko-index uses.

## Plan

As above. Multi-language gates, if wanted, would extend roko-gate's enum (new wiring, not this cleanup).

## Done when

The `[[verify]]` passes.

## Notes

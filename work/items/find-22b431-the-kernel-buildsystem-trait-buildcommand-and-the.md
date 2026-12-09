+++
id = "find-22b431"
kind = "finding"
title = "The kernel BuildSystem trait, BuildCommand and the five language-crate impls were exercised only by their own tests; the gates run builds through roko-gate's own BuildSystem enum"
status = "open"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-lang-typescript"]
created = 2026-12-10
updated = 2026-12-10
source = "audit core CORE-14 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RD1 (core)"
anchors = ["crates/roko-lang-rust/src/lib.rs::RustLanguageProvider", "crates/roko-lang-go/src/lib.rs::GoLanguageProvider", "crates/roko-lang-typescript/src/lib.rs::TypeScriptLanguageProvider", "crates/roko-gate/src/payload.rs::BuildSystem"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e crates/roko-core/src/build.rs && ! grep -rq 'impl BuildSystem for' crates --include='*.rs' && cargo build -p roko-lang-rust -p roko-lang-go -p roko-lang-typescript -p roko-index"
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

+++
id = "bug-138295"
kind = "bug"
title = "The fuzz crate can't build as committed: fuzz/Cargo.toml has no [workspace] table and the root workspace doesn't exclude it, so cargo fuzz build fails with 'current package believes it's in a workspace' (REPO-12)"
status = "open"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["fuzz"]
created = 2026-12-14
updated = 2026-12-14
last_verified = 2026-12-14
source = "the refactor round's audits (tmp/refactor-2026-12-09/audit/), re-checked on main 0e1f86c01 on 2026-12-14"
discovered_from = "agent:team-lead (refactor round 2026-12-09)"
anchors = ["fuzz/Cargo.toml", "Cargo.toml"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q '\"fuzz\"' Cargo.toml || grep -q '^\\[workspace\\]' fuzz/Cargo.toml"
+++

## Problem

`fuzz/Cargo.toml` (package `roko-fuzz`, `cargo-fuzz = true`) has no `[workspace]` table, and the root `Cargo.toml`'s
`exclude` lists only the chain crates. Cargo then treats `fuzz/` as an unlisted member of the root workspace and
refuses to build it ("current package believes it's in a workspace when it's not").

## Why it matters

Goal tooling. The fuzz targets (e.g. `fuzz_config_toml`) can't run, so nothing fuzzes the config parser.

## Plan

Add `"fuzz"` to the root `exclude` (or an empty `[workspace]` table to fuzz/Cargo.toml, as cargo-fuzz generates), then
build each target once with `cargo +nightly fuzz build` and say in CONTRIBUTING.md how to run them.

## Done when

`cargo +nightly fuzz build` succeeds in fuzz/.

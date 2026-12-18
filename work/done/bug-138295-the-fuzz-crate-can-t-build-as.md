+++
id = "bug-138295"
kind = "bug"
title = "The fuzz crate can't build as committed: fuzz/Cargo.toml has no [workspace] table and the root workspace doesn't exclude it, so cargo fuzz build fails with 'current package believes it's in a workspace' (REPO-12)"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["fuzz"]
created = 2026-12-14
updated = 2026-12-15
last_verified = 2026-12-15
last_verified_rev = "be9b28c68"
source = "the refactor round's audits (tmp/refactor-2026-12-09/audit/), re-checked on main 0e1f86c01 on 2026-12-14"
discovered_from = "agent:team-lead (refactor round 2026-12-09)"
anchors = ["fuzz/Cargo.toml", "Cargo.toml"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q '\"fuzz\"' Cargo.toml || grep -q '^\\[workspace\\]' fuzz/Cargo.toml"

[closed]
at = 2026-12-15
at_ts = "2026-12-15T13:19:40Z"
commit = "be9b28c68"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-15T12:26:06Z"
forced = false
evidence = "fuzz/Cargo.toml has an empty [workspace] table (the cargo fuzz init --fuzzing-workspace template; chosen over a root exclude so the fix sits in the fuzz crate); jsonl_parse.rs no longer imports roko_fs::ClassifiedRecord (deleted in 1c7fd345d) and roko-fs left the deps; fuzz/Cargo.lock is committed, seeded from the root lockfile. cargo-fuzz is not installed, so rcargo +nightly check --manifest-path fuzz/Cargo.toml --bins checks all eight targets: red first with main manifest (current package believes it is in a workspace) and with the workspace fix alone (E0432 on ClassifiedRecord), green after. CONTRIBUTING.md Checks says how to list, build and run the targets."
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

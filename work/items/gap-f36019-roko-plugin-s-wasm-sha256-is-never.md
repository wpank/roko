+++
id = "gap-f36019"
kind = "gap"
title = "roko-plugin's wasm_sha256 is never set or checked, though its doc said the loader re-verifies it"
status = "open"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-plugin"]
created = 2026-10-08
updated = 2026-12-22
last_verified = 2026-12-22
last_verified_rev = "0fce7fe60"
source = "stash-triage-2026-10-08 (roko-worktree-archive/2026-10-08-stash-triage/TRIAGE.md)"
discovered_from = "stash triage side finding"
anchors = ["crates/roko-plugin/src/manifest.rs::PluginManifestFile", "crates/roko-plugin/src/registry.rs::validate_wasm_abi"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

hold = "until WASM extension loading returns; then refuse to load on a wasm_sha256 mismatch (q-67bb42 (5), 2026-10-15). Its old verify passed vacuously (crates/roko-plugin/src/dependency.rs:279 writes wasm_sha256: None); replace it when the work starts"

[[verify]]
command = "grep -rqw 'fn a_wasm_binary_whose_sha256_differs_is_refused' crates/roko-plugin/ && cargo test -p roko-plugin a_wasm_binary_whose_sha256_differs_is_refused"
+++

## Problem

`PluginManifestFile::wasm_sha256` (`crates/roko-plugin/src/manifest.rs`) was documented as "the loader re-verifies the
on-disk binary before executing any hooks. Set during installation". Nothing sets the field and nothing checks it,
so a reader trusted a check that does not exist.

## Why it matters

Plugin integrity: a tampered WASM binary would run unchecked while the docs say otherwise. The WASM runtime is
dormant today, so the risk is latent.

## Where

`crates/roko-plugin/src/manifest.rs::PluginManifestFile::wasm_sha256`, the plugin installer and the WASM loader.

## Current state

The doc comment now says the field is not checked (batch 24). The 2026-09-21 stash had an implementation (triage:
`roko-worktree-archive/2026-10-08-stash-triage/unsure-05-wasm-checksum.patch`).

## Plan

Set the checksum at install time and verify it before loading the module; refuse a mismatch. Or, if WASM plugins are
not planned, remove the field.

## Done when

- [ ] Installation records the hash and loading refuses a mismatched binary, or the field is removed.
- [ ] `[[verify]]` passes.

2026-10-15 decision q-67bb42 (Will's decision 9, the coordinator's recommendation; he can veto it): (5) implement the wasm_sha256 check (refuse to load on a mismatch) in the change that brings WASM extension loading back; held until then.

2026-12-22 sweep at 0fce7fe60: unchanged. f1386baaf (2026-12-09) deleted crates/roko-plugin/src/dependency.rs, whose `wasm_sha256: None` made the old verify pass vacuously; the verify now fails as it should, but any other mention of the field (a struct literal, a test) would still pass it without a check. registry.rs::validate_wasm_abi (:630) reads the binary at registration and is the natural place to record or compare the hash.

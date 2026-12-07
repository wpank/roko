+++
id = "bug-7139cc"
kind = "bug"
title = "cargo-deny fails release PR #89 on advisories published after its last green audit: url < 2.5.9 and serde_json < 1.0.157 (fixed within semver) and curve25519-dalek 4.1.3's AVX-512 backend (fixed only in 5.1.0; the backend compiles only on nightly, so a reviewed ignore)"
status = "done"
triage = "verified"
severity = "p1"
goal = "release"
size = "S"
subsystem = ["ci"]
created = 2026-12-07
updated = 2026-12-07
last_verified = 2026-12-07
last_verified_rev = "a50e38941"
source = "the lead's re-check of release PR #89 after a two-week pause (cargo-deny run 45043181945 at 05f88181d)"
discovered_from = "agent:team-lead (round v8)"
anchors = ["deny.toml", "Cargo.lock"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = ["bug-996dc9"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "cargo deny check"

[closed]
at = 2026-12-07
at_ts = "2026-12-07T11:30:33Z"
commit = "a50e38941"
forced = false
evidence = "a50e38941: Cargo.lock takes url 2.5.9 (RUSTSEC-2026-0592; form_urlencoded 1.2.3) and serde_json 1.0.157 (RUSTSEC-2026-0649, RUSTSEC-2026-0650); deny.toml ignores RUSTSEC-2026-0620 (curve25519-dalek 4.1.3, whose AVX-512 backend compiles only on nightly) with its path and reason. Locally, in a CI-like env: cargo deny check passes (advisories, bans, licenses, sources); fmt and clippy -D warnings pass; cargo test --workspace --no-fail-fast ran 18,175 passed and 11 failed, none from this change (nine roko-agent doctests hit a stale rmeta-only rustls in the cloned target and passed on a re-run; two fail wherever sccache is on PATH, bug-e7dd35). The Supply-chain audit on PR #89 runs after the push."
+++

## Problem

The "Supply-chain audit" check (`cargo deny check`, `.github/workflows/deny.yml`), which branch protection requires,
fails release PR #89 (`release/2026-11-18`, head 05f88181d, run 45043181945). It passed at 789ee7d2e on 2026-11-19.
Advisories published since then fail it:

| Advisory | Crate (in Cargo.lock) | Kind | Fix |
|---|---|---|---|
| RUSTSEC-2026-0592 | url 2.5.8 | vulnerability: stack overflow in `Url::origin()` on nested `blob:` URLs | ≥ 2.5.9 |
| RUSTSEC-2026-0649 | serde_json 1.0.151 | vulnerability: parsing a `Value` from untrusted input can overflow the stack | ≥ 1.0.157 |
| RUSTSEC-2026-0650 | serde_json 1.0.151 | vulnerability: deserializing `RawValue` from a map skips JSON validation | ≥ 1.0.157 |
| RUSTSEC-2026-0620 | curve25519-dalek 4.1.3 | vulnerability: scalar multiplication bug in the AVX-512 backend | 5.1.0 only, which ed25519-dalek 2 precludes |

A plain `cargo update -p url` locked nothing on the first try, apparently from a stale index cache. `--precise 2.5.9`
took it. url 2.5.9 needs Rust 1.63, well under the workspace's 1.91.

CI's audit also warns that four ignores match no crate (RUSTSEC-2024-0436 paste, RUSTSEC-2024-0449 unsafe-libyaml,
RUSTSEC-2026-0173 proc-macro-error2, RUSTSEC-2026-0441 pin-utils). They are warnings, not errors, and an older
cargo-deny may still match them, so this item leaves them in place.

## Why it matters

- #89 can't merge while a required check fails, and Will wants GitHub up to date.
- url and serde_json parse untrusted input in roko serve's routes and roko's provider clients. Their fixes are within
  semver, so not taking them ships known stack-overflow and validation defects.
- Goal: release.

## Plan

1. `cargo update -p url --precise 2.5.9` (form_urlencoded follows, 1.2.2 → 1.2.3) and `cargo update -p serde_json`
   (1.0.151 → 1.0.157).
2. Add a reviewed ignore for RUSTSEC-2026-0620 to deny.toml.
   - In curve25519-dalek 4.1.3 the AVX-512 backend compiles only under `cfg(nightly)`, which its build.rs sets for a
     nightly compiler: `src/backend/mod.rs`, `cfg(all(curve25519_dalek_backend = "simd", nightly))`.
   - roko builds with stable 1.96.1 (rust-toolchain.toml and CI) and enables only alloc, digest and
     precomputed-tables, so that code is never compiled.
   - The crate comes through ed25519-dalek 2 in roko-core and through jsonwebtoken 10 inside octocrab. Revisit when
     both move to ed25519-dalek 3.
3. Run `cargo deny check`, fmt, clippy and the full workspace tests in a CI-like env, then push to #89.

## Done when

`cargo deny check` passes (advisories, bans, licenses and sources), and #89's Supply-chain audit is green.

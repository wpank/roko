+++
id = "bug-9518a1"
kind = "bug"
title = "roko config secrets set replaces ~/.roko/.env from an unlocked read, so two writers at once lose one's key"
status = "open"
triage = "verified"
severity = "p3"
goal = "release"
size = "S"
subsystem = ["roko-cli/secrets"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
source = "audit durability DUR-10 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/durability.md#DUR-10"
anchors = ["crates/roko-cli/src/secrets.rs::set_env_file_var", "crates/roko-fs/src/atomic.rs::lock_sibling"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'roko_fs::lock_sibling(path)' crates/roko-cli/src/secrets.rs && grep -rqw 'fn set_env_file_var_waits_for_the_files_lock' crates/roko-cli/src/ && grep -rqw 'fn concurrent_sets_keep_every_key' crates/roko-cli/src/ && cargo test -p roko-cli --lib secrets::tests::"
+++

## Problem

`set_env_file_var` (`crates/roko-cli/src/secrets.rs`), the one writer of a `.env` file, read `~/.roko/.env`, upserted
one line and replaced the file with `atomic_write_owner_only`, with no lock. Two writers at once (`roko setup`'s key
prompt and `roko config secrets set`, `roko config set` of a secret key, or two scripted sets) each replaced the file
from the same old copy, so one's key was lost. A test with two threads setting different keys 40 times each ended with
one key at its fourth value instead of its last.

## Why it matters

Goal release: first-run setup and scripted key management write this file; a lost provider key fails the next run
with an auth error far from its cause. Found by the round-3 durability audit (DUR-10).

## Where

- `crates/roko-cli/src/secrets.rs::set_env_file_var`: the read-modify-write.
- `crates/roko-fs/src/atomic.rs::with_locked_json_transaction_bounded`: the same sibling-lock pattern, for JSON.

## Current state

At main 6cc95ee07 as described. The write itself was already atomic and owner-only (0600).

## Plan

Add `roko_fs::lock_sibling(path)`: an exclusive `fs2` lock on the stable `<file>.lock` sibling (`.env.lock`), held
until dropped; `with_locked_json_transaction_bounded` takes its lock through it. `set_env_file_var` holds it across
the read, the upsert and the replace, which stays `atomic_write_owner_only` (0600).

## Done when

A set waits while another holder has the file's lock; two threads setting different keys end with both at their last
values in a 0600 file. The `[[verify]]` runs the secrets tests.

## Notes

`roko_core::secrets::FileStore` (the `--project` store, `.roko/secrets.toml`) still persists the cache it loaded at
`open`; its production users open it per call, so the window is short. roko-core cannot use roko-fs's lock; not
changed here.
